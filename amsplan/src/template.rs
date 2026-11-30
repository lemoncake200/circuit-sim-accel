//! Tiny template language over a JSON value (a Mustache subset), so site files
//! can be written by hand without Rust changes.
//!
//! ```text
//! {{NAME}}                 value of NAME (string, number or bool)
//! {{#LIST}} ... {{/LIST}}  repeat for each item of an array; inside, item fields
//!                          are visible by name (outer names stay visible).
//!                          A bool shows the block once when true.
//! {{^LIST}} ... {{/LIST}}  show the block when LIST is empty / false / missing
//! {{.}}                    the current item itself (for lists of strings)
//! {{! comment }}           dropped
//! ```
//!
//! A name that is not defined anywhere is an error (catches typos), except in
//! `{{^...}}` which treats a missing name as empty.

use serde_json::Value;

enum Node {
    Text(String),
    Var(String),
    Section {
        name: String,
        inverted: bool,
        body: Vec<Node>,
    },
}

/// A line holding only one section/comment tag (plus spaces) is "standalone":
/// it is dropped from the output entirely, so templates can put tags on their
/// own lines without leaving blank lines.
fn strip_standalone(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        let t = line.trim();
        let standalone = t.starts_with("{{")
            && t.ends_with("}}")
            && t.matches("{{").count() == 1
            && matches!(
                t[2..].trim_start().chars().next(),
                Some('#' | '^' | '/' | '!')
            );
        if standalone {
            out.push_str(t);
        } else {
            out.push_str(line);
        }
    }
    out
}

fn parse(src: &str) -> Result<Vec<Node>, String> {
    let src = strip_standalone(src);
    let mut stack: Vec<(String, bool, Vec<Node>)> = vec![(String::new(), false, vec![])];
    let mut rest = src.as_str();
    while let Some(i) = rest.find("{{") {
        if i > 0 {
            stack
                .last_mut()
                .unwrap()
                .2
                .push(Node::Text(rest[..i].to_string()));
        }
        let after = &rest[i + 2..];
        let j = after.find("}}").ok_or("unclosed {{ in template")?;
        let tag = after[..j].trim();
        rest = &after[j + 2..];
        if let Some(name) = tag.strip_prefix('#') {
            stack.push((name.trim().to_string(), false, vec![]));
        } else if let Some(name) = tag.strip_prefix('^') {
            stack.push((name.trim().to_string(), true, vec![]));
        } else if let Some(name) = tag.strip_prefix('/') {
            let (open, inverted, body) = stack.pop().unwrap();
            if stack.is_empty() || open != name.trim() {
                return Err(format!(
                    "{{{{/{}}}}} does not close {{{{#{open}}}}}",
                    name.trim()
                ));
            }
            stack.last_mut().unwrap().2.push(Node::Section {
                name: open,
                inverted,
                body,
            });
        } else if !tag.starts_with('!') {
            stack.last_mut().unwrap().2.push(Node::Var(tag.to_string()));
        }
    }
    if !rest.is_empty() {
        stack
            .last_mut()
            .unwrap()
            .2
            .push(Node::Text(rest.to_string()));
    }
    if stack.len() != 1 {
        return Err(format!(
            "unclosed section {{{{#{}}}}}",
            stack.last().unwrap().0
        ));
    }
    Ok(stack.pop().unwrap().2)
}

fn lookup<'a>(ctx: &[&'a Value], name: &str) -> Option<&'a Value> {
    if name == "." {
        return ctx.last().copied();
    }
    ctx.iter().rev().find_map(|v| v.get(name))
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(a) => a.iter().map(scalar).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn render_nodes(nodes: &[Node], ctx: &mut Vec<&Value>, out: &mut String) -> Result<(), String> {
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Var(name) => {
                let v = lookup(ctx, name)
                    .ok_or_else(|| format!("unknown template variable {{{{{name}}}}}"))?;
                out.push_str(&scalar(v));
            }
            Node::Section {
                name,
                inverted: true,
                body,
            } => {
                if !truthy(lookup(ctx, name)) {
                    render_nodes(body, ctx, out)?;
                }
            }
            Node::Section { name, body, .. } => {
                let v = lookup(ctx, name)
                    .ok_or_else(|| format!("unknown template section {{{{#{name}}}}}"))?;
                match v {
                    Value::Array(items) => {
                        for it in items {
                            ctx.push(it);
                            let r = render_nodes(body, ctx, out);
                            ctx.pop();
                            r?;
                        }
                    }
                    other if truthy(Some(other)) => render_nodes(body, ctx, out)?,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

pub fn render(template: &str, data: &Value) -> Result<String, String> {
    let nodes = parse(template)?;
    let mut out = String::with_capacity(template.len());
    let mut ctx = vec![data];
    render_nodes(&nodes, &mut ctx, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vars_and_sections() {
        let d = json!({"A": "x", "N": 3, "L": [{"n": "a"}, {"n": "b"}], "E": [], "T": true});
        assert_eq!(
            render("a={{A}} b={{ A }} n={{N}}", &d).unwrap(),
            "a=x b=x n=3"
        );
        assert_eq!(render("{{#L}}[{{n}}{{A}}]{{/L}}", &d).unwrap(), "[ax][bx]");
        assert_eq!(
            render("{{^E}}none{{/E}}{{^MISSING}}!{{/MISSING}}", &d).unwrap(),
            "none!"
        );
        assert_eq!(render("{{#T}}yes{{/T}}{{! c }}", &d).unwrap(), "yes");
        let d2 = json!({"S": ["a", "b"]});
        assert_eq!(render("{{#S}}{{.}},{{/S}}", &d2).unwrap(), "a,b,");
        assert_eq!(
            render("start\n{{#L}}\nline {{n}}\n{{/L}}\nend\n", &d).unwrap(),
            "start\nline a\nline b\nend\n"
        );
    }

    #[test]
    fn errors() {
        let d = json!({"A": "x"});
        assert!(render("{{B}}", &d).unwrap_err().contains("{{B}}"));
        assert!(render("{{A", &d).is_err());
        assert!(render("{{#A}}x", &d).is_err());
        assert!(render("{{#A}}x{{/B}}", &d).is_err());
    }
}
