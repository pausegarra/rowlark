use sqlx::{Decode, Row, Type};

use super::super::domain::{Failure, Result, RowWrites};

pub(super) struct WriteTarget {
    pub columns: Vec<(String, String)>,
    pub keys: Vec<String>,
}

impl WriteTarget {
    pub fn column_type(&self, name: &str) -> Result<&str> {
        self.columns
            .iter()
            .find(|(column, _)| column == name)
            .map(|(_, kind)| kind.as_str())
            .ok_or_else(|| Failure::new("validation", "This column cannot be edited."))
    }

    pub fn read<R: Row>(
        &self,
        rows: &[R],
        start: usize,
        read_values: impl Fn(&R, usize) -> sqlx::Result<Vec<Option<String>>>,
    ) -> sqlx::Result<RowWrites>
    where
        for<'a> Option<String>: Decode<'a, R::Database> + Type<R::Database>,
        usize: sqlx::ColumnIndex<R>,
    {
        let mut keys = Vec::with_capacity(rows.len());
        let mut values = Vec::with_capacity(rows.len());
        for row in rows {
            let value_start = start + self.keys.len();
            let key = (start..value_start)
                .map(|index| row.try_get_unchecked::<Option<String>, _>(index))
                .collect::<sqlx::Result<Vec<_>>>()?;
            keys.push(key.into_iter().collect::<Option<Vec<_>>>());
            values.push(read_values(row, value_start)?);
        }
        Ok(RowWrites {
            columns: self.columns.iter().map(|(name, _)| name.clone()).collect(),
            keys,
            values,
        })
    }

    pub fn validate_key(&self, key: &[String]) -> Result<()> {
        if key.is_empty() || key.len() != self.keys.len() {
            return Err(Failure::new(
                "validation",
                "The row key is missing or has changed. Refresh the table.",
            ));
        }
        Ok(())
    }
}

pub(super) fn check_affected(affected: u64) -> Result<()> {
    match affected {
        1 => Ok(()),
        0 => Err(row_changed()),
        _ => Err(Failure::new(
            "rowChanged",
            "The row key matched multiple rows. Refresh the table.",
        )),
    }
}

pub(super) fn row_changed() -> Failure {
    Failure::new(
        "rowChanged",
        "The row changed or is no longer available. Refresh the table.",
    )
}
