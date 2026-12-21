use std::sync::Arc;

use async_trait::async_trait;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn, NSAlertStyle, NSFont, NSTextView};
use objc2_foundation::{NSSize, NSString};
use tokio::sync::{oneshot, Mutex};

use super::super::{
    application::agent_queries::ApproveAgentQuery,
    domain::{Engine, Profile},
};

pub struct DesktopApproval {
    reveal: Arc<dyn Fn() + Send + Sync>,
    prompt: Arc<Mutex<()>>,
}

impl DesktopApproval {
    pub fn new(reveal: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            reveal: Arc::new(reveal),
            prompt: Arc::default(),
        }
    }
}

#[async_trait]
impl ApproveAgentQuery for DesktopApproval {
    async fn approve(&self, profile: &Profile, sql: &str, location: Option<&str>) -> bool {
        let prompt = self.prompt.clone().lock_owned().await;
        let (sender, receiver) = oneshot::channel();
        let target = match profile.engine {
            Engine::Bigquery => format!(
                "{} · {} ({})",
                profile.name,
                profile.project,
                location
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or(&profile.location),
            ),
            Engine::Postgres | Engine::Mysql => {
                format!("{} · {}/{}", profile.name, profile.host, profile.database)
            }
            Engine::Sqlite => profile.name.clone(),
        };
        let sql = sql.to_owned();
        let reveal = self.reveal.clone();
        DispatchQueue::main().exec_async(move || {
            // Keep at most one prompt open, even if the client drops the request.
            let _prompt = prompt;
            if !sender.is_closed() {
                reveal();
                let _ = sender.send(confirm(&target, &sql));
            }
        });
        receiver.await.unwrap_or(false)
    }
}

fn confirm(target: &str, sql: &str) -> bool {
    let Some(main_thread) = MainThreadMarker::new() else {
        return false;
    };
    let alert = NSAlert::new(main_thread);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str("Run production query?"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "An MCP client requests permission to run SQL on {target}."
    )));

    let scroll = NSTextView::scrollablePlainDocumentContentTextView(main_thread);
    scroll.setFrameSize(NSSize::new(460.0, 180.0));
    scroll.setHasVerticalScroller(true);
    let Some(text) = scroll
        .documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
    else {
        return false;
    };
    text.setString(&NSString::from_str(sql));
    text.setEditable(false);
    text.setTextContainerInset(NSSize::new(8.0, 8.0));
    text.setFont(NSFont::fontWithName_size(&NSString::from_str("Menlo"), 12.0).as_deref());
    alert.setAccessoryView(Some(&scroll));

    let cancel = alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let run = alert.addButtonWithTitle(&NSString::from_str("Run query"));
    cancel.setKeyEquivalent(&NSString::from_str("\r"));
    run.setKeyEquivalent(&NSString::from_str(""));
    alert.runModal() == NSAlertSecondButtonReturn
}
