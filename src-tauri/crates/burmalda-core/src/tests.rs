use super::*;
use serde_json::Value;
use tokio::sync::mpsc;

struct Offline;

impl LinkOpener for Offline {
    fn open_url(&self, _: &str) -> Result<()> {
        panic!("unexpected external link")
    }
}

pub(crate) fn engine(root: &std::path::Path) -> (Engine, mpsc::UnboundedReceiver<(String, Value)>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::new(EngineConfig {
        data_dir: root.join("data"),
        documents_dir: root.join("documents"),
        events: Arc::new(tx),
        opener: Arc::new(Offline),
    })
    .unwrap();
    (engine, rx)
}
