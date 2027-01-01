use super::{ServerView, config::ServerInput, import::McpImportResult};
use crate::{Engine, error::Result};

impl Engine {
    pub async fn mcp_servers_list(&self) -> Result<Vec<ServerView>> {
        self.mcp.list()
    }

    pub async fn mcp_import(&self, json: String) -> Result<McpImportResult> {
        let mut grants = self.grants.lock().await;
        let result = self.mcp.import_json(&json)?;
        if result.imported + result.updated > 0 {
            grants.clear();
        }
        Ok(result)
    }

    pub async fn mcp_server_save(&self, input: ServerInput) -> Result<ServerView> {
        let mut grants = self.grants.lock().await;
        let view = self.mcp.change(|_| Ok(input))?;
        grants.clear();
        Ok(view)
    }

    pub async fn mcp_server_set_enabled(&self, id: String, enabled: bool) -> Result<ServerView> {
        let mut grants = self.grants.lock().await;
        let view = self.mcp.toggle(&id, Some(enabled))?;
        grants.clear();
        Ok(view)
    }

    pub async fn mcp_server_set_tool_enabled(
        &self,
        id: String,
        tool: String,
        enabled: bool,
    ) -> Result<ServerView> {
        let mut grants = self.grants.lock().await;
        let view = self.mcp.set_tool_enabled(&id, &tool, enabled)?;
        grants.clear();
        Ok(view)
    }

    pub async fn mcp_server_reconnect(&self, id: String) -> Result<ServerView> {
        // Grants already include the connection identity. Preserve unrelated grants.
        self.mcp.toggle(&id, None)
    }

    pub async fn mcp_server_delete(&self, id: String) -> Result<()> {
        let mut grants = self.grants.lock().await;
        self.mcp.delete(&id)?;
        grants.clear();
        Ok(())
    }
}
