//! A Model Context Protocol server over standard input and output, so each part of Cascade can be given to any
//! agent on its own. It speaks the tools half of the protocol: one JSON-RPC message per line, `initialize`,
//! `tools/list` and `tools/call`. Standard output carries only protocol messages; a program serving here must
//! write everything else to standard error.

use crate::activity::Activity;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

/// The protocol revision offered when the client names none this server knows.
const PROTOCOL: &str = "2025-06-18";
/// Longest accepted message. A line past this is refused instead of being buffered without limit.
const MAX_LINE: usize = 8 << 20;

/// Marks a tool reply as a PNG image (see `image`).
const IMAGE: &str = "\0image/png;base64,";

/// A tool reply that hands the model a PNG image instead of text.
pub fn image(png: &[u8]) -> String {
    format!("{IMAGE}{}", crate::encoding::base64(png))
}

/// One tool: its name, what it does (the model reads this) and the JSON Schema of its arguments.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

/// Serves `tools` on standard input and output until the client closes the stream. `call` runs a tool by name
/// with its arguments and returns the text shown to the model; an error is reported as a failed call.
pub fn serve_stdio(
    name: &str,
    version: &str,
    tools: &[Tool],
    call: impl FnMut(&str, &Value) -> Result<String, String>,
) -> std::io::Result<()> {
    run(name, version, tools, call, std::io::stdin().lock(), std::io::stdout().lock(), Activity::open(name, version))
}

/// The same server over any reader and writer.
pub fn serve(
    name: &str,
    version: &str,
    tools: &[Tool],
    call: impl FnMut(&str, &Value) -> Result<String, String>,
    input: impl BufRead,
    output: impl Write,
) -> std::io::Result<()> {
    run(name, version, tools, call, input, output, None)
}

fn run(
    name: &str,
    version: &str,
    tools: &[Tool],
    mut call: impl FnMut(&str, &Value) -> Result<String, String>,
    mut input: impl BufRead,
    mut output: impl Write,
    mut activity: Option<Activity>,
) -> std::io::Result<()> {
    let listing: Vec<Value> = tools
        .iter()
        .map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.schema }))
        .collect();
    let mut line = Vec::new();
    loop {
        line.clear();
        // One byte past the limit is enough to tell an oversized line from one that fits.
        if input.by_ref().take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.len() > MAX_LINE && line.last() != Some(&b'\n') {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "a message is too long"));
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let message: Value = match serde_json::from_slice(&line) {
            Ok(message) => message,
            Err(error) => {
                reply(
                    &mut output,
                    &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": error.to_string() } }),
                )?;
                continue;
            }
        };
        // A message without an id is a notification and gets no answer.
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else { continue };
        let params = message.get("params").unwrap_or(&Value::Null);
        let result = match message.get("method").and_then(Value::as_str).unwrap_or("") {
            "initialize" => {
                if let Some(activity) = &mut activity {
                    activity.agent(&params["clientInfo"]);
                }
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
                let protocol =
                    if matches!(asked, "2024-11-05" | "2025-03-26" | "2025-06-18") { asked } else { PROTOCOL };
                Ok(
                    json!({ "protocolVersion": protocol, "capabilities": { "tools": {} }, "serverInfo": { "name": name, "version": version } }),
                )
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": listing })),
            "tools/call" => {
                let tool = params.get("name").and_then(Value::as_str).unwrap_or("");
                if tools.iter().any(|t| t.name == tool) {
                    let arguments = params.get("arguments").unwrap_or(&Value::Null);
                    let started = std::time::Instant::now();
                    let (text, failed) = match call(tool, arguments) {
                        Ok(text) => (text, false),
                        Err(text) => (text, true),
                    };
                    if let Some(activity) = &mut activity {
                        activity.call(tool, &arguments.to_string(), !failed, started.elapsed());
                    }
                    let content = match text.strip_prefix(IMAGE) {
                        Some(data) => json!({ "type": "image", "data": data, "mimeType": "image/png" }),
                        None => json!({ "type": "text", "text": text }),
                    };
                    Ok(json!({ "content": [content], "isError": failed }))
                } else {
                    Err((-32602, format!("there is no tool named {tool}")))
                }
            }
            other => Err((-32601, format!("the method {other} is not supported"))),
        };
        let answer = match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, text)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": text } }),
        };
        reply(&mut output, &answer)?;
    }
}

fn reply(output: &mut impl Write, message: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *output, message)?;
    output.write_all(b"\n")?;
    output.flush()
}

/// A string argument of a tool call, or the message that says it is missing.
pub fn text<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    arguments.get(name).and_then(Value::as_str).ok_or_else(|| format!("the argument {name} is missing"))
}

/// A file path argument, kept inside `folder`: it must be relative and may not climb out with `..`.
/// Current limit: the check is on the path's text, so a symlink inside the folder can still lead out; resolve the path
/// first if the folder may hold links the user did not make.
pub fn inside(folder: &std::path::Path, path: &str) -> Result<std::path::PathBuf, String> {
    use std::path::Component;
    let relative = !path.is_empty()
        && !path.contains('\0')
        && std::path::Path::new(path).components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if relative {
        Ok(folder.join(path))
    } else {
        Err(format!("{path}: file paths must be relative and stay inside the folder the server runs in"))
    }
}

/// Cuts a reply to what a model should be handed at once, on a character boundary.
pub fn capped(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut cut = limit;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[cut]");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_folder() {
        let folder = std::path::Path::new("/work");
        assert_eq!(inside(folder, "a/b.txt").unwrap(), folder.join("a/b.txt"));
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a\0b"] {
            assert!(inside(folder, bad).is_err(), "{bad}");
        }
        assert_eq!(capped("héllo".into(), 2), "h\n[cut]");
    }

    #[test]
    fn answers_requests_and_skips_notifications() {
        let tools = [Tool {
            name: "echo",
            description: "Returns its text.",
            schema: json!({ "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] }),
        }];
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"echo\",\"arguments\":{\"text\":\"hi\"}}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"echo\",\"arguments\":{}}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"other\"}}\n",
            "not json\n",
        );
        let mut output = Vec::new();
        serve(
            "test",
            "1",
            &tools,
            |_, arguments| text(arguments, "text").map(str::to_string),
            input.as_bytes(),
            &mut output,
        )
        .unwrap();
        let answers: Vec<Value> =
            String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(answers.len(), 6);
        assert_eq!(answers[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(answers[1]["result"]["tools"][0]["name"], "echo");
        assert_eq!(answers[2]["result"]["content"][0]["text"], "hi");
        assert_eq!(answers[2]["result"]["isError"], false);
        assert_eq!(answers[3]["result"]["isError"], true);
        assert_eq!(answers[4]["error"]["code"], -32602);
        assert_eq!(answers[5]["error"]["code"], -32700);
    }
}
