//! `sharepoint schema` - machine-readable description of all commands.
//!
//! This command must work with no authentication, no config file, and no
//! network access. It is the first thing an agent calls when it knows nothing
//! about the tool.

use serde_json::{Value, json};

pub fn run(command_filter: Option<&str>) -> crate::error::Result<()> {
    let mut schema = json!({
        "clispec": "0.3",
        "name": "sharepoint",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Agent-friendly SharePoint Online CLI with JSON output, structured exit codes, and schema introspection",
        "global_args": [
            {
                "name": "--output",
                "type": "string",
                "enum": ["auto", "text", "json"],
                "default": "auto",
                "description": "Output format. auto emits JSON when stdout is not a TTY; text always emits human-friendly output; json always emits JSON."
            },
            {
                "name": "-o",
                "type": "string",
                "enum": ["auto", "text", "json"],
                "default": "auto",
                "description": "Short alias for --output."
            },
            {
                "name": "--quiet",
                "type": "boolean",
                "default": false,
                "description": "Suppress informational messages on stderr."
            },
            {
                "name": "--yes",
                "short": "-y",
                "type": "boolean",
                "default": false,
                "description": "Skip confirmation prompts for destructive operations."
            },
            {
                "name": "--no-color",
                "type": "boolean",
                "default": false,
                "description": "Disable ANSI color."
            },
            {
                "name": "--profile",
                "type": "string",
                "required": false,
                "description": "Active config profile. Env: SHAREPOINT_PROFILE."
            },
            {
                "name": "--tenant",
                "type": "string",
                "required": false,
                "description": "Tenant ID or domain override. Env: SHAREPOINT_TENANT_ID."
            },
            {
                "name": "--client-id",
                "type": "string",
                "required": false,
                "description": "Azure app client ID override. Env: SHAREPOINT_CLIENT_ID."
            }
        ],
        "commands": [
            {
                "name": "auth",
                "description": "Manage authentication tokens. Subcommands: login, logout, status.",
                "mutating": true,
                "subcommands": [
                    {
                        "name": "login",
                        "description": "Sign in: device-code flow (graph backend) or interactive browser (rest backend).",
                        "mutating": true,
                        "args": [],
                        "output_fields": [
                            {"name": "username", "type": "string"},
                            {"name": "name", "type": "string"},
                            {"name": "tenant_id", "type": "string"},
                            {"name": "backend", "type": "string", "description": "(rest backend only)"},
                            {"name": "host", "type": "string", "description": "(rest backend only)"}
                        ]
                    },
                    {
                        "name": "logout",
                        "description": "Sign out: delete cached tokens (graph backend) or the stored browser session (rest backend).",
                        "mutating": true,
                        "args": [],
                        "output_fields": [
                            {"name": "removed", "type": "integer"},
                            {"name": "backend", "type": "string", "description": "(rest backend only)"},
                            {"name": "host", "type": "string", "description": "(rest backend only)"}
                        ]
                    },
                    {
                        "name": "status",
                        "description": "Show cached credentials (graph: accounts, expiry, scopes; rest: browser session) and verify them.",
                        "mutating": false,
                        "args": [
                            {"name": "--offline", "type": "boolean", "required": false, "default": false, "description": "Inspect cached credentials without contacting SharePoint or Microsoft Graph."},
                            {"name": "--limit", "type": "integer", "required": false, "default": 50, "description": "Maximum number of accounts to show (graph backend only)."},
                            {"name": "--page", "type": "string", "required": false, "description": "Opaque pagination cursor from a previous response's `next` field (Graph accounts only)."},
                            {"name": "--fields", "type": "string[]", "required": false, "description": "Comma-separated item fields to include (e.g. username,expires_at; rest backend: host,username,captured_at)."}
                        ],
                        "output_fields": [
                            {"name": "backend", "type": "string", "description": "(rest backend only)"},
                            {"name": "total", "type": "integer"},
                            {"name": "next", "type": "string | null"},
                            {"name": "items", "type": "object[]"},
                            {"name": "verified", "type": "boolean"},
                            {"name": "identity", "type": "object | null"}
                        ]
                    }
                ]
            },
            {
                "name": "profile",
                "description": "List, select, or remove configuration profiles.",
                "mutating": true,
                "subcommands": [
                    {
                        "name": "list",
                        "description": "List configured profiles and identify the active one.",
                        "mutating": false,
                        "args": [],
                        "output_fields": [
                            {"name": "total", "type": "integer"},
                            {"name": "items", "type": "object[]"}
                        ]
                    },
                    {
                        "name": "use",
                        "description": "Select the default profile for future commands.",
                        "mutating": true,
                        "args": [{"name": "name", "type": "string", "required": true, "description": "Profile name."}],
                        "output_fields": [
                            {"name": "profile", "type": "string"},
                            {"name": "active", "type": "boolean"}
                        ]
                    },
                    {
                        "name": "remove",
                        "description": "Remove a profile and its cached Graph tokens.",
                        "mutating": true,
                        "args": [{"name": "name", "type": "string", "required": true, "description": "Profile name."}],
                        "output_fields": [
                            {"name": "profile", "type": "string"},
                            {"name": "removed", "type": "boolean"}
                        ]
                    }
                ]
            },
            {
                "name": "config",
                "description": "Inspect the resolved configuration. Subcommands: show, path.",
                "mutating": true,
                "subcommands": [
                    {
                        "name": "show",
                        "description": "Print the resolved config with secrets masked.",
                        "mutating": false,
                        "args": [],
                        "output_fields": [
                            {"name": "profile", "type": "string", "description": "Active profile name."},
                            {"name": "tenant_id", "type": "string | null", "description": "Azure AD tenant ID or domain."},
                            {"name": "client_id", "type": "string | null", "description": "Entra public-client app client ID."},
                            {"name": "default_site", "type": "string | null", "description": "Default SharePoint site name or URL for this profile."},
                            {"name": "read_only", "type": "boolean", "description": "Whether write operations are blocked for this profile."},
                            {"name": "site_aliases", "type": "object", "description": "Map of alias names to site URLs or names."},
                            {"name": "graph_endpoint", "type": "string", "description": "Microsoft Graph API base URL."},
                            {"name": "login_endpoint", "type": "string", "description": "Azure AD login base URL."},
                            {"name": "backend", "type": "string", "description": "API backend: graph or rest."},
                            {"name": "sharepoint_host", "type": "string | null", "description": "SharePoint tenant host used by the rest backend."},
                            {"name": "rest_endpoint", "type": "string | null", "description": "Base URL for SharePoint REST calls."},
                            {"name": "session_path", "type": "string", "description": "Absolute path to the browser session store."},
                            {"name": "config_path", "type": "string", "description": "Absolute path to the resolved config file."},
                            {"name": "cache_path", "type": "string", "description": "Absolute path to the token cache directory."}
                        ]
                    },
                    {
                        "name": "path",
                        "description": "Print the absolute path to the config file.",
                        "mutating": false,
                        "args": []
                    }
                ]
            },
            {
                "name": "init",
                "description": "Interactive setup: write a config profile and sign in (device code for graph, browser for rest).",
                "mutating": true,
                "args": [],
                "output_fields": [
                    {"name": "username", "type": "string", "description": "UPN of the signed-in account (e.g. user@contoso.com)."},
                    {"name": "name", "type": "string", "description": "Display name of the signed-in account."},
                    {"name": "tenant_id", "type": "string", "description": "Azure AD tenant GUID for the signed-in account."}
                ]
            },
            {
                "name": "sites use",
                "description": "Set the default site for the active profile. Writes the config file; idempotent and safe to re-run.",
                "mutating": true,
                "args": [
                    {"name": "site", "type": "string", "required": true, "description": "Site name or URL."}
                ],
                "output_fields": [
                    {"name": "profile", "type": "string"},
                    {"name": "default_site", "type": "string"}
                ]
            },
            {
                "name": "sites",
                "description": "Discover and select SharePoint sites. Subcommands: list, use.",
                "mutating": true,
                "subcommands": [
                    {
                        "name": "list",
                        "description": "Without --query: followed sites (graph) or all sites via search (rest); with --query: search.",
                        "mutating": false,
                        "args": [
                            {"name": "--query", "type": "string", "required": false, "description": "Search query; omit to list followed sites (graph) or all sites via search (rest)."},
                            {"name": "--limit", "type": "integer", "required": false, "default": 50, "description": "Maximum number of items to return."},
                            {"name": "--offset", "type": "integer", "required": false, "default": 0, "description": "Number of items to skip (applied client-side)."},
                            {"name": "--all", "type": "boolean", "required": false, "default": false, "description": "Fetch all pages (ignores --limit)."},
                            {"name": "--page", "type": "string", "required": false, "description": "Opaque pagination cursor from a previous response's `next` field."},
                            {"name": "--fields", "type": "string[]", "required": false, "description": "Comma-separated list of fields to include in each item (e.g. id,name,url)."}
                        ],
                        "output_fields": [
                            {"name": "items", "type": "object[]"},
                            {"name": "total", "type": "integer | null", "description": "Size of the complete result set; null when this response alone does not establish it (more pages remain, or the response resumed from --page)."},
                            {"name": "next", "type": "string | null"},
                            {"name": "source", "type": "string"}
                        ]
                    },
                    {
                        "name": "use",
                        "description": "Set the default site for the active profile.",
                        "mutating": true,
                        "args": [
                            {"name": "site", "type": "string", "required": true, "description": "Site name or URL."},
                            {"name": "--yes", "type": "boolean", "required": false, "default": false, "description": "Skip confirmation prompt (required when stdin is not a TTY)."}
                        ],
                        "output_fields": [
                            {"name": "profile", "type": "string"},
                            {"name": "default_site", "type": "string"}
                        ]
                    }
                ]
            },
            {
                "name": "drives",
                "description": "List document libraries (drives) for a site. Subcommands: list.",
                "mutating": true,
                "subcommands": [
                    {
                        "name": "list",
                        "description": "List drives (document libraries) for a site.",
                        "mutating": false,
                        "args": [
                            {"name": "site", "type": "string", "required": true, "description": "Site reference: URL, spo://SiteName, or 'default'."},
                            {"name": "--limit", "type": "integer", "required": false, "default": 50, "description": "Maximum number of items to return."},
                            {"name": "--all", "type": "boolean", "required": false, "default": false, "description": "Return all drives (ignores --limit)."},
                            {"name": "--page", "type": "string", "required": false, "description": "Opaque pagination cursor from a previous response's `next` field."},
                            {"name": "--fields", "type": "string[]", "required": false, "description": "Comma-separated fields to include in each item (e.g. id,name,drive_type)."}
                        ],
                        "output_fields": [
                            {"name": "items", "type": "object[]"},
                            {"name": "total", "type": "integer"},
                            {"name": "next", "type": "string | null"}
                        ]
                    }
                ]
            },
            {
                "name": "files",
                "description": "Browse, search, and download files from SharePoint drives. Subcommands: ls, stat, download, find.",
                "mutating": true,
                "subcommands": [
                    {
                        "name": "ls",
                        "description": "List items in a folder.",
                        "mutating": false,
                        "args": [
                            {"name": "REF", "type": "string", "required": true, "description": "Reference: a SharePoint URL (on any site, subsite or the tenant root), Site:Library/path, :Library/path (default site) or spo://Site/Library/path."},
                            {"name": "--recursive", "type": "boolean", "required": false, "default": false, "description": "List all items recursively. Cannot be combined with --limit/--all/--page."},
                            {"name": "--limit", "type": "integer", "required": false, "default": 200, "description": "Maximum number of items per response."},
                            {"name": "--all", "type": "boolean", "required": false, "default": false, "description": "Fetch all pages."},
                            {"name": "--page", "type": "string", "required": false, "description": "Opaque pagination cursor from a previous response's `next` field."},
                            {"name": "--fields", "type": "string[]", "required": false, "description": "Comma-separated fields to include in each item (e.g. name,size,kind)."}
                        ],
                        "output_fields": [
                            {"name": "items", "type": "object[]"},
                            {"name": "total", "type": "integer | null", "description": "Number of items in the folder; null when unknown (Graph backend while more pages remain, or after --page)."},
                            {"name": "next", "type": "string | null"}
                        ]
                    },
                    {
                        "name": "stat",
                        "description": "Show metadata for a single file or folder.",
                        "mutating": false,
                        "args": [
                            {"name": "REF", "type": "string", "required": true, "description": "Item reference or SharePoint sharing link (REST profile)."}
                        ],
                        "output_fields": [
                            {"name": "id", "type": "string"},
                            {"name": "name", "type": "string"},
                            {"name": "kind", "type": "string"},
                            {"name": "size", "type": "integer | null"},
                            {"name": "modified", "type": "string | null"},
                            {"name": "download_url", "type": "string | null"},
                            {"name": "site", "type": "object"},
                            {"name": "drive", "type": "object"}
                        ]
                    },
                    {
                        "name": "download",
                        "description": "Download a file or Teams transcript to a local path or stdout.",
                        "mutating": false,
                        "args": [
                            {"name": "REF", "type": "string", "required": true, "description": "File reference, SharePoint sharing link, or Teams transcript content URL. Sharing and transcript URLs require a REST profile for the link's host."},
                            {"name": "--path", "type": "path", "required": false, "description": "Destination path. Use `-` to write to stdout."},
                            {"name": "--overwrite", "type": "boolean", "required": false, "default": false, "description": "Overwrite the file if it already exists."},
                            {"name": "--format", "type": "string", "required": false, "enum": ["vtt", "json"], "default": "vtt", "description": "Form of a Teams transcript: `vtt` is WebVTT without speaker names; `json` is the stored document, whose `entries` carry `speakerDisplayName`, `text`, `startOffset` and `endOffset`. A usage error for any other REF."}
                        ],
                        "output_fields": [
                            {"name": "path", "type": "string"},
                            {"name": "bytes", "type": "integer"}
                        ]
                    },
                    {
                        "name": "find",
                        "description": "Search for files by query and/or name glob within the referenced folder and its subfolders.",
                        "mutating": false,
                        "args": [
                            {"name": "REF", "type": "string", "required": true, "description": "Library or folder to search (Site:Library/folder or spo://Site/Library/folder)."},
                            {"name": "--query", "type": "string", "required": false, "description": "Full-text search query."},
                            {"name": "--name", "type": "string", "required": false, "description": "Shell glob to filter results by file name."},
                            {"name": "--limit", "type": "integer", "required": false, "default": 200, "description": "Maximum number of results."},
                            {"name": "--all", "type": "boolean", "required": false, "default": false, "description": "Fetch all pages."},
                            {"name": "--page", "type": "string", "required": false, "description": "Opaque pagination cursor from a previous response's `next` field."},
                            {"name": "--fields", "type": "string[]", "required": false, "description": "Comma-separated fields to include in each item."}
                        ],
                        "output_fields": [
                            {"name": "items", "type": "object[]"},
                            {"name": "total", "type": "integer | null", "description": "Number of matches in the complete result set; null when this response alone does not establish it (more pages remain, or the response resumed from --page)."},
                            {"name": "next", "type": "string | null"}
                        ]
                    }
                ]
            }
        ],
        "errors": [
            {
                "kind": "invalid_input",
                "exit_code": 2,
                "retryable": false,
                "description": "Bad user input, missing required argument, or invalid configuration."
            },
            {
                "kind": "auth",
                "exit_code": 3,
                "retryable": false,
                "description": "Authentication or token failure. Run `sharepoint auth login` to refresh."
            },
            {
                "kind": "permission_denied",
                "exit_code": 3,
                "retryable": false,
                "description": "The service denied access (HTTP 403). Check the account's permissions and applicable policies."
            },
            {
                "kind": "read_only",
                "exit_code": 2,
                "retryable": false,
                "description": "Write operation blocked because SHAREPOINT_READ_ONLY=true or read_only=true in config."
            },
            {
                "kind": "conflict",
                "exit_code": 7,
                "retryable": false,
                "description": "Resource already exists with an incompatible configuration."
            },
            {
                "kind": "not_found",
                "exit_code": 4,
                "retryable": false,
                "description": "Site, drive, or item not found."
            },
            {
                "kind": "api_error",
                "exit_code": 5,
                "retryable": false,
                "description": "The remote API (Graph or SharePoint REST) returned a non-2xx response."
            },
            {
                "kind": "rate_limit",
                "exit_code": 6,
                "retryable": true,
                "description": "Too many requests; Microsoft 365 is rate-limiting this client."
            },
            {
                "kind": "unexpected_error",
                "exit_code": 1,
                "retryable": true,
                "description": "Unexpected local or transport error."
            }
        ]
    });
    enrich_v0_3(&mut schema);
    if let Some(filter) = command_filter {
        let commands = schema["commands"].as_array_mut().expect("commands array");
        commands.retain(|command| command["name"] == filter);
        if commands.is_empty() {
            return Err(crate::error::CliError::NotFound(format!(
                "command '{filter}' is not declared"
            )));
        }
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&schema).expect("serialize schema")
    );
    Ok(())
}

fn flatten_commands(commands: &[Value], prefix: &str, output: &mut Vec<Value>) {
    for command in commands {
        let Some(object) = command.as_object() else {
            continue;
        };
        let local_name = object
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = if prefix.is_empty() || local_name.starts_with(&format!("{prefix} ")) {
            local_name.to_string()
        } else {
            format!("{prefix} {local_name}")
        };
        if let Some(children) = object.get("subcommands").and_then(Value::as_array) {
            flatten_commands(children, &name, output);
            continue;
        }
        let mut leaf = object.clone();
        leaf.remove("subcommands");
        leaf.insert("name".into(), json!(name));
        let value = Value::Object(leaf);
        if let Some(existing) = output
            .iter()
            .position(|item| item.get("name") == value.get("name"))
        {
            output[existing] = value;
        } else {
            output.push(value);
        }
    }
}

fn enrich_v0_3(schema: &mut Value) {
    schema["output"] = json!({"tty":"text","piped":"json"});
    schema["x-environment"] = crate::config::ENVIRONMENT
        .iter()
        .map(|var| json!({"name": var.name, "description": var.description}))
        .collect();
    let source = schema["commands"].as_array().cloned().unwrap_or_default();
    let mut commands = Vec::new();
    flatten_commands(&source, "", &mut commands);
    if !commands.iter().any(|command| command["name"] == "schema") {
        commands.push(json!({
            "name":"schema",
            "description":"Print the machine-readable clispec v0.3 schema.",
            "mutating":false,
            "effects":"read_only",
            "cardinality":"single",
            "stdout_schema":{"$ref":"https://clispec.dev/schema/v0.3.json"},
            "args":[{"name":"--command","type":"string","description":"Return only one complete command path"}]
        }));
    }
    commands.push(json!({
        "name":"doctor",
        "description":"Check configuration, credentials, and Microsoft Graph or SharePoint REST access.",
        "mutating":false,
        "effects":"read_only",
        "cardinality":"single",
        "args":[{"name":"--offline","type":"boolean","description":"Skip the network connectivity check"}],
        "output_fields":[{"name":"checks","type":"array","items":{"type":"object"}},{"name":"healthy","type":"boolean"}]
    }));
    commands.push(json!({
        "name":"tui",
        "description":"Browse sites, libraries and files interactively, and download files. Needs an interactive terminal; agents and scripts should use the other commands.",
        "mutating":true,
        "output_kind":"opaque",
        "media_type":"text/x-terminal",
        "args":[{"name":"REF","type":"string","description":"Where to start: a site, library, folder or file, in any form files accepts"}]
    }));
    commands.push(json!({
        "name":"completions",
        "description":"Generate a shell completion script.",
        "mutating":false,
        "effects":"read_only",
        "output_kind":"opaque",
        "media_type":"text/plain",
        "args":[{"name":"shell","type":"string","required":true,"description":"Shell name"}]
    }));

    for command in &mut commands {
        let Some(object) = command.as_object_mut() else {
            continue;
        };
        let name = object["name"].as_str().unwrap_or_default().to_string();
        if name == "files download" {
            object.insert("mutating".into(), json!(true));
        }
        let mutating = object["mutating"].as_bool().unwrap_or(false);
        object.insert(
            "effects".into(),
            json!(if !mutating {
                "read_only"
            } else if matches!(
                name.as_str(),
                "auth logout"
                    | "profile use"
                    | "profile remove"
                    | "sites use"
                    | "files download"
                    | "tui"
            ) {
                "idempotent"
            } else {
                "non_idempotent"
            }),
        );
        if object.get("output_kind").and_then(Value::as_str) == Some("opaque") {
            object.remove("cardinality");
            object.remove("stdout_schema");
            continue;
        }

        let unbounded = matches!(
            name.as_str(),
            "auth status" | "sites list" | "drives list" | "files ls" | "files find"
        );
        object.insert(
            "cardinality".into(),
            json!(if unbounded { "unbounded" } else { "bounded" }),
        );
        if unbounded {
            object.insert(
                "pagination".into(),
                json!({
                    "style":"cursor",
                    "cursor_field":"next",
                    "cursor_arg":"--page",
                    "limit_arg":"--limit"
                }),
            );
            object.insert("fields_arg".into(), json!("--fields"));
        }
        if matches!(name.as_str(), "profile remove" | "sites use") {
            object.insert("confirmation_bypass_arg".into(), json!("--yes"));
        }
        if name == "config show" {
            object.insert("example".into(), json!({"args":["config","show"]}));
        }

        if let Some(args) = object.get_mut("args").and_then(Value::as_array_mut) {
            for arg in args {
                if arg["name"] == "--limit" {
                    let description = arg["description"].as_str().unwrap_or("");
                    arg["description"] =
                        json!(format!("{description} Must be a positive integer."));
                }
            }
        }
        if let Some(fields) = object
            .get_mut("output_fields")
            .and_then(Value::as_array_mut)
        {
            for field in fields {
                let Some(field) = field.as_object_mut() else {
                    continue;
                };
                if let Some(kind) = field.get("type").and_then(Value::as_str).map(str::to_owned) {
                    if let Some(base) = kind.strip_suffix(" | null") {
                        field.insert("type".into(), json!(base));
                        field.insert("nullable".into(), json!(true));
                    } else if let Some(base) = kind.strip_suffix("[]") {
                        field.insert("type".into(), json!("array"));
                        field.insert("items".into(), json!({"type":base}));
                    }
                }
            }
        }
        if !object.contains_key("output_fields") && !object.contains_key("stdout_schema") {
            object.insert("stdout_schema".into(), json!({}));
        }
    }
    schema["commands"] = Value::Array(commands);
}
