use std::{
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use google_cloud_auth::credentials::{Builder, CacheableResource, Credentials};
use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Map, Value};
use tokio::{process::Command, sync::Mutex};
use url::Url;
use uuid::Uuid;

use super::super::domain::*;

const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const GCLOUD_LOGIN: &[&str] = &["auth", "login", "--update-adc", "--force", "--no-activate"];

#[derive(Default)]
pub struct Adc {
    credentials: Mutex<Option<Credentials>>,
}

fn gcloud_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut candidates: Vec<_> = std::env::split_paths(&path)
        .map(|p| p.join("gcloud"))
        .collect();
    candidates.extend(
        [
            "/opt/homebrew/bin/gcloud",
            "/opt/homebrew/share/google-cloud-sdk/bin/gcloud",
            "/usr/local/bin/gcloud",
            "/usr/local/share/google-cloud-sdk/bin/gcloud",
        ]
        .map(PathBuf::from),
    );
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join("google-cloud-sdk/bin/gcloud"));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

fn local_adc() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config/gcloud/application_default_credentials.json"))
}

fn login_can_refresh() -> bool {
    if std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").is_some() {
        return false;
    }
    match local_adc().and_then(|path| std::fs::read(path).ok()) {
        None => true,
        Some(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| value["type"].as_str().map(|kind| kind == "authorized_user"))
            .unwrap_or(false),
    }
}

fn expired_credentials(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(cause) = current {
        let message = cause.to_string().to_ascii_lowercase();
        if [
            "invalid_grant",
            "invalid_rapt",
            "reauth",
            "token has been expired or revoked",
        ]
        .iter()
        .any(|marker| message.contains(marker))
        {
            return true;
        }
        current = cause.source();
    }
    false
}

impl Adc {
    pub async fn login(&self) -> Result<()> {
        if std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").is_some() {
            return Err(Failure::new(
                "adc",
                "GOOGLE_APPLICATION_CREDENTIALS sets the identity for this session.",
            ));
        }
        let mut credentials = self.credentials.lock().await;
        self.sign_in().await?;
        *credentials = None;
        Ok(())
    }

    async fn sign_in(&self) -> Result<()> {
        let executable = gcloud_path().ok_or_else(|| {
            Failure::new(
                "gcloudMissing",
                "Install Google Cloud CLI to sign in to BigQuery.",
            )
        })?;
        let mut command = Command::new(executable);
        if let Some(home) = std::env::var_os("HOME") {
            command.env(
                "CLOUDSDK_CONFIG",
                PathBuf::from(home).join(".config/gcloud"),
            );
        }
        let status = tokio::time::timeout(
            Duration::from_secs(300),
            command
                .args(GCLOUD_LOGIN)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await
        .map_err(|_| Failure::new("adcLogin", "Sign-in timed out. Reconnect to try again."))?
        .map_err(|_| Failure::new("adcLogin", "Could not start Google Cloud CLI."))?;
        if !status.success() {
            return Err(Failure::new(
                "adcLogin",
                "Google sign-in did not complete. Reconnect to try again.",
            ));
        }
        Ok(())
    }

    async fn headers(&self, refresh: bool) -> Result<reqwest::header::HeaderMap> {
        let mut access = self.credentials.lock().await;
        if refresh {
            *access = None;
        }
        let allow_login = login_can_refresh();
        if access.is_none() && allow_login && local_adc().is_none_or(|path| !path.is_file()) {
            self.sign_in().await?;
        }
        for attempt in 0..2 {
            if access.is_none() {
                *access = Some(
                    Builder::default()
                        .with_scopes([SCOPE])
                        .build()
                        .map_err(|_| {
                            Failure::new(
                                "adc",
                                "Could not read Google credentials. Check your ADC configuration.",
                            )
                        })?,
                );
            }
            let credentials = access.as_ref().expect("credentials set");
            let headers = tokio::time::timeout(
                Duration::from_secs(12),
                credentials.headers(Default::default()),
            )
            .await
            .map_err(|_| {
                Failure::new(
                    "network",
                    "Google did not respond when validating credentials.",
                )
            })?;
            match headers {
                Ok(CacheableResource::New { data, .. }) => return Ok(data),
                Err(error)
                    if attempt == 0 && allow_login && (refresh || expired_credentials(&error)) =>
                {
                    *access = None;
                    self.sign_in().await?;
                }
                _ => {
                    return Err(Failure::new(
                        "adc",
                        "Could not validate Google credentials. Check ADC and reconnect.",
                    ))
                }
            }
        }
        Err(Failure::new("adc", "Could not refresh Google credentials."))
    }
}

pub struct BigQuery {
    adc: Arc<Adc>,
    client: Client,
    project: String,
    billing: String,
    location: String,
    max_bytes: Option<u64>,
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn count(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}
fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn error_from_response(status: StatusCode, response: &Value) -> Failure {
    let error = &response["error"];
    let reason = string(&error["errors"][0]["reason"]);
    let kind = match (status, reason) {
        (_, "bytesBilledLimitExceeded") => "budget",
        (_, "stopped") => "cancelled",
        (StatusCode::UNAUTHORIZED, _) => "adc",
        (StatusCode::FORBIDDEN, _) | (_, "accessDenied" | "permissionDenied") => "permission",
        (StatusCode::NOT_FOUND, _) => "notFound",
        (_, "invalidQuery") => "sql",
        (status, _) if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
            "network"
        }
        _ => "bigquery",
    };
    Failure::new(
        kind,
        error["message"]
            .as_str()
            .unwrap_or("BigQuery rejected the operation."),
    )
    .with_database_code(if reason.is_empty() {
        status.as_u16().to_string()
    } else {
        reason.to_owned()
    })
}

impl BigQuery {
    pub fn new(profile: &Profile, adc: Arc<Adc>) -> Result<Self> {
        Ok(Self {
            adc,
            client: Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(18))
                .build()
                .map_err(|_| Failure::new("network", "Could not start the HTTPS client."))?,
            project: profile.project.trim().into(),
            billing: if profile.billing_project.trim().is_empty() {
                profile.project.trim()
            } else {
                profile.billing_project.trim()
            }
            .into(),
            location: profile.location.trim().into(),
            max_bytes: profile.max_bytes_billed.parse().ok(),
        })
    }

    async fn request(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let mut url =
            Url::parse("https://bigquery.googleapis.com/bigquery/v2/").expect("fixed URL");
        url.path_segments_mut()
            .expect("hierarchical URL")
            .pop_if_empty()
            .extend(path);
        for refresh in [false, true] {
            let headers = self.adc.headers(refresh).await?;
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .headers(headers)
                .query(query);
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request
                .send()
                .await
                .map_err(|_| Failure::new("network", "Network error connecting to BigQuery."))?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !refresh {
                continue;
            }
            let payload: Value = response.json().await.map_err(|_| {
                Failure::new(
                    "bigquery",
                    format!("BigQuery returned an invalid response ({status})."),
                )
            })?;
            return if status.is_success() {
                Ok(payload)
            } else {
                Err(error_from_response(status, &payload))
            };
        }
        Err(Failure::new(
            "adc",
            "BigQuery rejected the Google credentials.",
        ))
    }

    async fn get_job(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Value> {
        for delay in [250, 750, 1500] {
            match self.request(Method::GET, path, query, None).await {
                Err(error) if error.code == "network" => {
                    tokio::time::sleep(Duration::from_millis(delay)).await
                }
                result => return result,
            }
        }
        self.request(Method::GET, path, query, None).await
    }

    async fn list(&self, path: &[&str], key: &str) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut token = String::new();
        loop {
            let params: Vec<_> = if token.is_empty() {
                vec![]
            } else {
                vec![("pageToken", token.as_str())]
            };
            let mut page = self.request(Method::GET, path, &params, None).await?;
            if let Value::Array(values) = page[key].take() {
                all.extend(values);
            }
            let next = string(&page["nextPageToken"]);
            if next.is_empty() || next == token {
                break;
            }
            token = next.into();
        }
        Ok(all)
    }

    async fn table(&self, object: &Object) -> Result<Value> {
        self.request(
            Method::GET,
            &[
                "projects",
                &self.project,
                "datasets",
                &object.namespace,
                "tables",
                &object.name,
            ],
            &[],
            None,
        )
        .await
    }

    fn location<'a>(&'a self, location: Option<&'a str>) -> &'a str {
        location
            .filter(|location| !location.trim().is_empty())
            .unwrap_or(&self.location)
    }

    fn configuration(&self, sql: &str, dry_run: bool) -> Value {
        let mut query = json!({"query": sql, "useLegacySql": false, "useQueryCache": !dry_run});
        if !dry_run {
            if let Some(max_bytes) = self.max_bytes {
                query["maximumBytesBilled"] = json!(max_bytes.to_string());
            }
        }
        json!({"dryRun": dry_run, "query": query})
    }
}

fn columns(fields: &Value) -> Vec<Column> {
    entries(fields)
        .map(|field| Column {
            name: string(&field["name"]).into(),
            data_type: if field["mode"] == "REPEATED" {
                format!("ARRAY<{}>", string(&field["type"]))
            } else {
                string(&field["type"]).into()
            },
            nullable: field["mode"] != "REQUIRED",
            primary: false,
            description: field["description"].as_str().map(str::to_owned),
        })
        .collect()
}

fn typed_value(field: &Value, value: &Value) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    if field["mode"] == "REPEATED" {
        return Value::Array(
            entries(value)
                .map(|item| scalar(field, &item["v"]))
                .collect(),
        );
    }
    scalar(field, value)
}

fn scalar(field: &Value, value: &Value) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    match string(&field["type"]) {
        "RECORD" | "STRUCT" => Value::Object(
            entries(&field["fields"])
                .zip(entries(&value["f"]))
                .map(|(field, cell)| {
                    (
                        string(&field["name"]).into(),
                        typed_value(field, &cell["v"]),
                    )
                })
                .collect::<Map<_, _>>(),
        ),
        "BOOL" | "BOOLEAN" => value
            .as_bool()
            .or_else(|| value.as_str()?.parse().ok())
            .map(Value::Bool)
            .unwrap_or_else(|| value.clone()),
        "FLOAT" | "FLOAT64" => value
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| value.clone()),
        "JSON" => value
            .as_str()
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or_else(|| value.clone()),
        "TIMESTAMP" => value
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .and_then(|value| {
                chrono::DateTime::from_timestamp_micros((value * 1_000_000.0).round() as i64)
            })
            .map(|value| json!(value.to_rfc3339()))
            .unwrap_or_else(|| value.clone()),
        _ => value.clone(),
    }
}

fn rows(fields: &Value, data: &Value) -> Vec<Vec<Value>> {
    entries(data)
        .map(|row| {
            entries(fields)
                .zip(entries(&row["f"]))
                .map(|(field, cell)| typed_value(field, &cell["v"]))
                .collect()
        })
        .collect()
}

#[async_trait]
impl Connector for BigQuery {
    async fn namespaces(&self) -> Result<Vec<Namespace>> {
        let datasets = self
            .list(&["projects", &self.project, "datasets"], "datasets")
            .await?;
        Ok(datasets
            .iter()
            .map(|dataset| Namespace {
                name: string(&dataset["datasetReference"]["datasetId"]).into(),
                location: dataset["location"].as_str().map(str::to_owned),
            })
            .collect())
    }

    async fn objects(&self, namespace: &Namespace) -> Result<Vec<Object>> {
        let tables = self
            .list(
                &[
                    "projects",
                    &self.project,
                    "datasets",
                    &namespace.name,
                    "tables",
                ],
                "tables",
            )
            .await?;
        Ok(tables
            .iter()
            .map(|table| Object {
                namespace: namespace.name.clone(),
                name: string(&table["tableReference"]["tableId"]).into(),
                kind: match string(&table["type"]) {
                    "VIEW" => "view",
                    "MATERIALIZED_VIEW" => "materialized view",
                    "EXTERNAL" => "external",
                    "SNAPSHOT" => "snapshot",
                    _ => "table",
                }
                .into(),
                location: namespace.location.clone(),
            })
            .collect())
    }

    async fn design(&self, object: &Object) -> Result<Design> {
        use super::bigquery_design;
        let table = self.table(object).await?;
        let mut design = bigquery_design::metadata(&table);
        if design.editable {
            let sql = bigquery_design::indexes_sql(&self.project, object);
            let result = self
                .query(&sql, object.location.as_deref(), &Operation::default())
                .await;
            match result.and_then(bigquery_design::index_metadata) {
                Ok(indexes) => design.indexes = indexes,
                Err(error) => design.index_error = Some(error.message),
            }
        }
        Ok(design)
    }

    async fn preview_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
    ) -> Result<SchemaPreview> {
        super::bigquery_design::plan(&self.project, object, &self.design(object).await?, change)
    }

    async fn apply_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
        approved: &SchemaPreview,
    ) -> Result<()> {
        let preview = self.preview_schema(object, change).await?;
        preview.check(approved)?;
        for (index, statement) in preview.statements.iter().enumerate() {
            if let Err(error) = self
                .query(statement, object.location.as_deref(), &Operation::default())
                .await
            {
                return Err(if index == 0 {
                    error
                } else {
                    Failure::new(
                        "partialSchemaChange",
                        format!(
                            "{index} statement(s) applied before BigQuery stopped: {}",
                            error.message
                        ),
                    )
                });
            }
        }
        Ok(())
    }

    async fn browse(&self, object: &Object, options: Browse) -> Result<Page> {
        let start = Instant::now();
        let table = self.table(object).await?;
        if matches!(string(&table["type"]), "VIEW" | "EXTERNAL") {
            return Err(Failure::new(
                "previewUnavailable",
                "Use the SQL editor to query this object.",
            ));
        }
        let limit = PAGE_SIZE.to_string();
        let offset = options.offset.to_string();
        let data = self
            .request(
                Method::GET,
                &[
                    "projects",
                    &self.project,
                    "datasets",
                    &object.namespace,
                    "tables",
                    &object.name,
                    "data",
                ],
                &[("startIndex", &offset), ("maxResults", &limit)],
                None,
            )
            .await?;
        let fields = &table["schema"]["fields"];
        let rows = rows(fields, &data["rows"]);
        let total = count(&data["totalRows"]);
        let has_more = data["pageToken"]
            .as_str()
            .is_some_and(|token| !token.is_empty())
            || total.is_some_and(|total| total > options.offset + rows.len() as u64);
        Ok(Page {
            columns: columns(fields),
            rows,
            total,
            has_more,
            elapsed_ms: start.elapsed().as_millis() as u64,
            ..Page::default()
        })
    }

    async fn query(
        &self,
        sql: &str,
        location: Option<&str>,
        operation: &Operation,
    ) -> Result<Page> {
        let start = Instant::now();
        let location = self.location(location);
        let id = format!("rowlark_{}", Uuid::new_v4().simple());
        self.request(
            Method::POST,
            &["projects", &self.billing, "jobs"],
            &[],
            Some(&json!({
                "jobReference": {"projectId": self.billing, "jobId": id, "location": location},
                "configuration": self.configuration(sql, false)
            })),
        )
        .await?;
        *operation.target.lock().await = Some(CancelTarget::Bigquery {
            id: id.clone(),
            location: location.into(),
        });
        let result = async {
            let path = ["projects", &self.billing, "jobs", &id];
            let job = loop {
                let job = self.get_job(&path, &[("location", location)]).await?;
                if job["status"]["state"] == "DONE" {
                    break job;
                }
                tokio::time::sleep(Duration::from_millis(650)).await;
            };
            let error = &job["status"]["errorResult"];
            if !error.is_null() {
                return Err(error_from_response(
                    StatusCode::BAD_REQUEST,
                    &json!({"error": {"message": error["message"], "errors": [error]}}),
                ));
            }
            let info = &job["statistics"]["query"];
            let mut result = Page {
                bytes_processed: info["totalBytesProcessed"].as_str().map(str::to_owned),
                bytes_billed: info["totalBytesBilled"].as_str().map(str::to_owned),
                affected: count(&info["numDmlAffectedRows"]),
                job_id: Some(id.clone()),
                elapsed_ms: start.elapsed().as_millis() as u64,
                ..Page::default()
            };
            if info["statementType"]
                .as_str()
                .is_some_and(|kind| !matches!(kind, "SELECT" | "SCRIPT"))
                && info["schema"].is_null()
            {
                return Ok(result);
            }
            let path = ["projects", &self.billing, "queries", &id];
            let mut token = String::new();
            while result.rows.len() < QUERY_LIMIT {
                let limit = (QUERY_LIMIT - result.rows.len()).min(1000).to_string();
                let mut params = vec![("location", location), ("maxResults", &limit)];
                if !token.is_empty() {
                    params.push(("pageToken", &token));
                }
                let page = self.get_job(&path, &params).await?;
                let fields = &page["schema"]["fields"];
                if result.columns.is_empty() {
                    result.columns = columns(fields);
                }
                result.rows.extend(rows(fields, &page["rows"]));
                result.total = result.total.or_else(|| count(&page["totalRows"]));
                result.affected = result
                    .affected
                    .or_else(|| count(&page["numDmlAffectedRows"]));
                token = string(&page["pageToken"]).into();
                if token.is_empty() {
                    break;
                }
            }
            result.has_more = !token.is_empty();
            Ok(result)
        }
        .await;
        *operation.target.lock().await = None;
        result.map_err(|mut error| {
            if error.code == "network" {
                error
                    .message
                    .push_str(&format!(" BigQuery job {id} ({location})."));
            }
            error
        })
    }

    async fn cancel(&self, target: &CancelTarget) -> Result<()> {
        let CancelTarget::Bigquery { id, location } = target else {
            return Err(Failure::new("cancel", "The query has already ended."));
        };
        self.request(
            Method::POST,
            &["projects", &self.billing, "jobs", id, "cancel"],
            &[("location", location)],
            None,
        )
        .await?;
        Ok(())
    }

    async fn estimate(&self, sql: &str, location: Option<&str>) -> Result<Estimate> {
        let job = self.request(Method::POST, &["projects", &self.billing, "jobs"], &[], Some(&json!({
            "jobReference": {"projectId": self.billing, "location": self.location(location)},
            "configuration": self.configuration(sql, true)
        }))).await?;
        let query = &job["statistics"]["query"];
        let value = count(&query["totalBytesProcessed"])
            .or_else(|| count(&job["statistics"]["totalBytesProcessed"]));
        let exceeds_limit = value
            .zip(self.max_bytes)
            .is_some_and(|(bytes, max)| bytes > max);
        let bytes = value
            .filter(|bytes| *bytes > 0 || query["totalBytesProcessedAccuracy"] == "PRECISE")
            .filter(|_| query["totalBytesProcessedAccuracy"] != "LOWER_BOUND")
            .map(|bytes| bytes.to_string());
        Ok(Estimate {
            bytes,
            exceeds_limit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reauthorizes_cli_and_writes_adc_without_switching_cli_account() {
        assert_eq!(
            GCLOUD_LOGIN,
            ["auth", "login", "--update-adc", "--force", "--no-activate"]
        );
        assert!(expired_credentials(&std::io::Error::other("invalid_grant")));
        assert!(!expired_credentials(&std::io::Error::other(
            "connection reset"
        )));
    }

    #[test]
    fn categorizes_access_denied_from_a_completed_job() {
        let error = error_from_response(
            StatusCode::BAD_REQUEST,
            &json!({"error": {
                "message": "Access Denied: missing bigquery.tables.getData",
                "errors": [{"reason": "accessDenied"}]
            }}),
        );
        assert_eq!(error.code, "permission");
        assert_eq!(error.message, "Access Denied: missing bigquery.tables.getData");
    }

    #[test]
    fn decodes_nested_and_repeated_values_without_losing_integer_precision() {
        let fields = json!([
            {"name":"id","type":"INTEGER"},
            {"name":"attributes","type":"RECORD","mode":"REPEATED","fields":[{"name":"active","type":"BOOLEAN"}]}
        ]);
        let data = json!([{"f":[{"v":"9223372036854775807"},{"v":[{"v":{"f":[{"v":"true"}]}}]}]}]);
        assert_eq!(
            rows(&fields, &data),
            vec![vec![json!("9223372036854775807"), json!([{"active":true}])]]
        );
    }
}
