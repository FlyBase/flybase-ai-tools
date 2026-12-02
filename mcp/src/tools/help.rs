//! Public MCP tool `get_help`: directs researchers to the FlyBase Helpmail contact form
//! when something in the MCP server does not appear to be working, they are stuck, or they
//! want to request a new tool or share feedback.

use crate::{
    output::{Envelope, complete},
    server::FlyBaseServer,
    telemetry::SERVER_VERSION,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Instant;

const TOOL: &str = "get_help";
pub const CONTACT_URL: &str = "https://flybase.org/contact/email?subject=mcp";
pub const CONTACT_BASE_URL: &str = "https://flybase.org/contact/email";
pub const SUBJECT_OPTION: &str = "MCP server";
pub const SUBJECT_VALUE: &str = "mcp";
pub const SERVICE_STATUS_URL: &str = "https://status.flybase.org";
pub const DOCUMENTATION_URL: &str = "https://github.com/FlyBase/flybase-ai-tools";
pub const WIKI_GUIDE_URL: &str = "https://wiki.flybase.org/wiki/FlyBase:MCP";

#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct GetHelpParams {}

#[tool_router(router = tool_router_help, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "get_help",
        description = "Get FlyBase Help (Helpmail) contact information when something in the FlyBase MCP server does not appear to be working, returns unexpected errors or results that appear incorrect, the user is stuck, or the user explicitly asks how to contact FlyBase, report an MCP bug, request a new tool or functionality, or send feedback. Returns the FlyBase contact form link pre-selected to the 'MCP server' subject along with live service status and documentation links. Do not call proactively after normal successful queries."
    )]
    pub async fn get_help(
        &self,
        Parameters(_p): Parameters<GetHelpParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let res = Ok(build_help_response(&self.release));
        Ok(complete(TOOL, started, res))
    }
}

pub(crate) fn build_help_response(release: &str) -> CallToolResult {
    Envelope::new(TOOL, release)
        .summary(format!(
            "If something in the FlyBase MCP server is not working, you are stuck, or you would like to request a new tool or share feedback, contact the FlyBase team via Helpmail at {CONTACT_URL} (pre-selected to Subject: \"{SUBJECT_OPTION}\"; if opening {CONTACT_BASE_URL} directly, choose \"{SUBJECT_OPTION}\" in the Subject dropdown). You can also check live service status at {SERVICE_STATUS_URL}."
        ))
        .link("contact_flybase", CONTACT_URL.into())
        .link("service_status", SERVICE_STATUS_URL.into())
        .link("documentation", DOCUMENTATION_URL.into())
        .link("wiki_guide", WIKI_GUIDE_URL.into())
        .field("contact_url", json!(CONTACT_URL))
        .field("contact_base_url", json!(CONTACT_BASE_URL))
        .field("subject_option", json!(SUBJECT_OPTION))
        .field("subject_value", json!(SUBJECT_VALUE))
        .field("server_version", json!(SERVER_VERSION))
        .field(
            "when_to_use",
            json!([
                "Something in the FlyBase MCP server appears broken, returns unexpected errors, or produces results that appear incorrect",
                "You are stuck on a FlyBase task or need a new MCP tool or capability",
                "You want to report an issue, ask a question about the MCP server, or send feedback to FlyBase"
            ]),
        )
        .field(
            "helpful_details",
            json!([
                "What biological question or task you were trying to accomplish",
                "Which FlyBase MCP tool(s) and FlyBase IDs or symbols were involved (if applicable)",
                "Any error message or how the result differed from what you expected",
                "Which AI client you are using (for example Claude, ChatGPT, Codex, Cursor, or Antigravity)"
            ]),
        )
        .field(
            "other_resources",
            json!({
                "service_status": SERVICE_STATUS_URL,
                "documentation": DOCUMENTATION_URL,
                "wiki_guide": WIKI_GUIDE_URL,
            }),
        )
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_response_contains_exact_contact_details() {
        let res = build_help_response("FB_TEST");
        assert_ne!(res.is_error, Some(true));
        let sc = res.structured_content.expect("structured content");
        assert_eq!(sc["tool"], "get_help");
        assert_eq!(sc["release"], "FB_TEST");
        assert_eq!(sc["contact_url"], CONTACT_URL);
        assert_eq!(sc["contact_base_url"], CONTACT_BASE_URL);
        assert_eq!(sc["subject_option"], "MCP server");
        assert_eq!(sc["subject_value"], "mcp");
        assert_eq!(sc["server_version"], SERVER_VERSION);
        assert_eq!(sc["links"]["contact_flybase"], CONTACT_URL);
        assert_eq!(sc["links"]["service_status"], SERVICE_STATUS_URL);
        assert_eq!(sc["links"]["documentation"], DOCUMENTATION_URL);
        assert_eq!(sc["links"]["wiki_guide"], WIKI_GUIDE_URL);
        assert!(!sc["when_to_use"].as_array().unwrap().is_empty());
        assert!(!sc["helpful_details"].as_array().unwrap().is_empty());
    }

    #[test]
    fn params_accept_empty_object_and_reject_unknown_fields() {
        let ok: Result<GetHelpParams, _> = serde_json::from_value(json!({}));
        assert!(ok.is_ok());
        let err: Result<GetHelpParams, _> = serde_json::from_value(json!({"message": "hi"}));
        assert!(err.is_err());
    }
}
