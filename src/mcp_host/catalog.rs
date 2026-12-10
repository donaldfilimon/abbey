//! Read-only MCP `resources` / `prompts` / `tasks` registries.
//!
//! Capabilities are advertised in `initialize` **only** when the corresponding
//! registry is non-empty. Every handler is structurally [`EffectClass::ReadOnly`]
//! — the same admission rule as [`super::tools`]: there is no way to describe a
//! mutating resource, prompt, or task here.

use serde_json::{Value, json};

use super::tools::{EffectClass, SAFE_TOOLS, ToolError};

/// One registered read-only resource.
#[derive(Debug, Clone, Copy)]
pub struct SafeResource {
    pub uri: &'static str,
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub mime_type: &'static str,
    pub effect: EffectClass,
    pub handler: fn() -> Result<Value, ToolError>,
}

impl SafeResource {
    #[must_use]
    pub fn descriptor(&self) -> Value {
        json!({
            "uri": self.uri,
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "mimeType": self.mime_type,
            "annotations": {
                "readOnlyHint": matches!(self.effect, EffectClass::ReadOnly),
            }
        })
    }
}

/// One registered read-only prompt template.
#[derive(Debug, Clone, Copy)]
pub struct SafePrompt {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub effect: EffectClass,
    pub handler: fn(&Value) -> Result<Value, ToolError>,
}

impl SafePrompt {
    #[must_use]
    pub fn descriptor(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "arguments": []
        })
    }
}

/// One registered read-only task descriptor (advertised only when present).
///
/// MCP task execution is out of scope for this read-only server; a registered
/// row exists solely so the capability object can stay honest when a future
/// read-only enumerator is wired. The shipped registry stays empty.
#[derive(Debug, Clone, Copy)]
pub struct SafeTask {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub effect: EffectClass,
}

impl SafeTask {
    #[must_use]
    pub fn descriptor(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "annotations": {
                "readOnlyHint": matches!(self.effect, EffectClass::ReadOnly),
            }
        })
    }
}

/// Shipped read-only resources: the same introspection surfaces as the tools.
pub const SAFE_RESOURCES: &[SafeResource] = &[
    SafeResource {
        uri: "abbey://status",
        name: "abbey_status",
        title: "Abbey runtime status",
        description: "Read Abbey's versioned runtime status as a JSON resource.",
        mime_type: "application/json",
        effect: EffectClass::ReadOnly,
        handler: status_resource,
    },
    SafeResource {
        uri: "abbey://claims",
        name: "abbey_claims",
        title: "Abbey capability claims",
        description: "Read Abbey's honesty ledger as a JSON resource.",
        mime_type: "application/json",
        effect: EffectClass::ReadOnly,
        handler: claims_resource,
    },
    SafeResource {
        uri: "abbey://platform",
        name: "abbey_platform",
        title: "Abbey host surface matrix",
        description: "Read the portable host surface matrix as a JSON resource.",
        mime_type: "application/json",
        effect: EffectClass::ReadOnly,
        handler: platform_resource,
    },
];

/// Shipped prompts: empty until a read-only template is explicitly registered.
pub const SAFE_PROMPTS: &[SafePrompt] = &[];

/// Shipped tasks: empty — the capability stays off the wire until registered.
pub const SAFE_TASKS: &[SafeTask] = &[];

#[must_use]
pub fn resources_payload(resources: &[SafeResource]) -> Value {
    json!({
        "resources": resources.iter().map(SafeResource::descriptor).collect::<Vec<_>>()
    })
}

#[must_use]
pub fn prompts_payload(prompts: &[SafePrompt]) -> Value {
    json!({
        "prompts": prompts.iter().map(SafePrompt::descriptor).collect::<Vec<_>>()
    })
}

#[must_use]
pub fn tasks_payload(tasks: &[SafeTask]) -> Value {
    json!({
        "tasks": tasks.iter().map(SafeTask::descriptor).collect::<Vec<_>>()
    })
}

pub fn read_resource(resources: &[SafeResource], uri: &str) -> Result<Value, ToolError> {
    let Some(resource) = resources.iter().find(|resource| resource.uri == uri) else {
        return Err(ToolError::new(format!("unknown resource `{uri}`")));
    };
    if !matches!(resource.effect, EffectClass::ReadOnly) {
        return Err(ToolError::new("resource effect is not read-only"));
    }
    let contents = (resource.handler)()?;
    let text = serde_json::to_string_pretty(&contents)
        .map_err(|error| ToolError::new(format!("resource encode failed: {error}")))?;
    Ok(json!({
        "contents": [{
            "uri": resource.uri,
            "mimeType": resource.mime_type,
            "text": text
        }]
    }))
}

pub fn get_prompt(
    prompts: &[SafePrompt],
    name: &str,
    arguments: &Value,
) -> Result<Value, ToolError> {
    let Some(prompt) = prompts.iter().find(|prompt| prompt.name == name) else {
        return Err(ToolError::new(format!("unknown prompt `{name}`")));
    };
    if !matches!(prompt.effect, EffectClass::ReadOnly) {
        return Err(ToolError::new("prompt effect is not read-only"));
    }
    (prompt.handler)(arguments)
}

fn empty_args() -> Value {
    Value::Object(serde_json::Map::new())
}

fn status_resource() -> Result<Value, ToolError> {
    tool_handler("abbey_status")(&empty_args())
}

fn claims_resource() -> Result<Value, ToolError> {
    tool_handler("abbey_claims")(&empty_args())
}

fn platform_resource() -> Result<Value, ToolError> {
    tool_handler("abbey_platform")(&empty_args())
}

fn tool_handler(name: &str) -> fn(&Value) -> Result<Value, ToolError> {
    SAFE_TOOLS
        .iter()
        .find(|tool| tool.name == name)
        .map(|tool| tool.handler)
        .expect("shipped resource mirrors a registered safe tool")
}
