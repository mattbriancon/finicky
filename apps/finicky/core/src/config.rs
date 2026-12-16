//! TOML configuration parsing, strict validation, URL/query parsing, and CEL routing.

use crate::browser::BrowserConfig;
use cel::common::ast::{operators, EntryExpr, Expr, IdedExpr, LiteralValue};
use cel::{Context, Deadline, Env, ExecutionError, Program, RuntimeOptions, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;
const MAX_RULES: usize = 256;
const MAX_EXPRESSION_BYTES: usize = 16_384;
const MAX_URL_BYTES: usize = 64 * 1024;
const MAX_COST_ITERATIONS: u64 = 10_000;
const INTERRUPT_CHECK_FREQUENCY: u64 = 100;
const EVAL_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opener {
    pub name: String,
    pub bundle_id: String,
    pub path: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    #[serde(default)]
    pub hide_icon: bool,
    #[serde(default = "default_true")]
    pub keep_running: bool,
    #[serde(default)]
    pub check_for_updates: bool,
    #[serde(default)]
    pub log_requests: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hide_icon: false,
            keep_running: true,
            check_for_updates: false,
            log_requests: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Browser {
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub app_type: String,
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub open_in_background: Option<bool>,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub when: String,
    #[serde(default)]
    pub browser: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    #[serde(default)]
    pub default_browser: String,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub browsers: BTreeMap<String, Browser>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub rule: String,
    pub target: String,
    pub browser: BrowserConfig,
}

pub struct Config {
    pub file: File,
    env: Arc<Env>,
    programs: Vec<Program>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StaticType {
    Bool,
    String,
    Int,
    UInt,
    Double,
    Bytes,
    Null,
    List(Box<StaticType>),
    Map(Box<StaticType>, Box<StaticType>),
    Url,
    Opener,
    Modifiers,
    Dyn,
}

impl StaticType {
    fn cel_name(&self) -> &'static str {
        match self {
            StaticType::Bool => "bool",
            StaticType::String => "string",
            StaticType::Int => "int",
            StaticType::UInt => "uint",
            StaticType::Double => "double",
            StaticType::Bytes => "bytes",
            StaticType::Null => "null",
            StaticType::List(_) => "list",
            StaticType::Map(_, _) | StaticType::Modifiers => "map",
            StaticType::Url => "config.URLInput",
            StaticType::Opener => "config.Opener",
            StaticType::Dyn => "dyn",
        }
    }
}

pub fn parse(data: &[u8]) -> Result<Config, String> {
    if data.len() > MAX_CONFIG_BYTES {
        return Err("config exceeds 1 MiB".to_string());
    }
    let text = std::str::from_utf8(data).map_err(|e| format!("TOML: invalid UTF-8: {e}"))?;
    let file: File = toml::from_str(text).map_err(|e| format!("TOML: {e}"))?;

    if file.default_browser.is_empty() || !file.browsers.contains_key(&file.default_browser) {
        return Err("default_browser must name a browser in [browsers]".to_string());
    }
    if file.options.check_for_updates {
        return Err(
            "check_for_updates must be false: this fork is updated by rebuilding locally"
                .to_string(),
        );
    }

    for (name, b) in &file.browsers {
        if b.app.trim().is_empty() {
            return Err(format!("browser {name:?}: app is required"));
        }
        match b.app_type.as_str() {
            "" | "appName" | "bundleId" | "path" => {}
            other => {
                return Err(format!("browser {name:?}: invalid app_type {other:?}"));
            }
        }
        let base_is_finicky = Path::new(&b.app)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("Finicky.app"));
        if b.app.eq_ignore_ascii_case("Finicky")
            || b.app.eq_ignore_ascii_case("se.johnste.finicky")
            || base_is_finicky
        {
            return Err(format!("browser {name:?} would send links back to Finicky"));
        }
    }

    if file.rules.len() > MAX_RULES {
        return Err("config exceeds 256 rules".to_string());
    }

    let mut env = Env::stdlib();
    env.set_options(
        RuntimeOptions::default()
            .with_max_iterations(MAX_COST_ITERATIONS)
            .with_interrupt_check_frequency(INTERRUPT_CHECK_FREQUENCY),
    );
    let env = Arc::new(env);

    let mut base_scope = HashMap::new();
    base_scope.insert("url".to_string(), StaticType::Url);
    base_scope.insert("opener".to_string(), StaticType::Opener);
    base_scope.insert("modifiers".to_string(), StaticType::Modifiers);

    let mut names = HashSet::new();
    let mut programs = Vec::with_capacity(file.rules.len());
    for (i, rule) in file.rules.iter().enumerate() {
        if rule.name.is_empty() || !names.insert(rule.name.as_str()) {
            return Err(format!("rule {}: name must be nonempty and unique", i + 1));
        }
        if !file.browsers.contains_key(&rule.browser) {
            return Err(format!(
                "rule {:?}: unknown browser {:?}",
                rule.name, rule.browser
            ));
        }
        if rule.when.len() > MAX_EXPRESSION_BYTES {
            return Err(format!(
                "rule {:?}: expression exceeds {MAX_EXPRESSION_BYTES} bytes",
                rule.name
            ));
        }
        let program = env
            .compile(&rule.when)
            .map_err(|e| format!("rule {:?}: {e}", rule.name))?;
        let output_ty = validate_expr(program.expression(), &base_scope)
            .map_err(|e| format!("rule {:?}: {e}", rule.name))?;
        if output_ty != StaticType::Bool {
            return Err(format!(
                "rule {:?}: when must return bool, got {}",
                rule.name,
                output_ty.cel_name()
            ));
        }
        programs.push(program);
    }

    Ok(Config {
        file,
        env,
        programs,
    })
}

fn validate_expr(
    ided: &IdedExpr,
    scope: &HashMap<String, StaticType>,
) -> Result<StaticType, String> {
    match &ided.expr {
        Expr::Unspecified => Err("empty expression".to_string()),
        Expr::Literal(lit) => Ok(match lit {
            LiteralValue::Boolean(_) => StaticType::Bool,
            LiteralValue::String(_) => StaticType::String,
            LiteralValue::Int(_) => StaticType::Int,
            LiteralValue::UInt(_) => StaticType::UInt,
            LiteralValue::Double(_) => StaticType::Double,
            LiteralValue::Bytes(_) => StaticType::Bytes,
            LiteralValue::Null => StaticType::Null,
        }),
        Expr::Ident(name) => scope
            .get(name)
            .cloned()
            .ok_or_else(|| format!("undeclared reference to '{name}'")),
        Expr::Select(sel) => {
            let operand_ty = validate_expr(&sel.operand, scope)?;
            let field = sel.field.as_str();
            let field_ty = match operand_ty {
                StaticType::Url => match field {
                    "scheme" | "host" | "port" | "path" | "full" => StaticType::String,
                    "query" => {
                        StaticType::Map(Box::new(StaticType::String), Box::new(StaticType::String))
                    }
                    _ => return Err(format!("undefined field '{field}'")),
                },
                StaticType::Opener => match field {
                    "name" | "bundle_id" | "path" => StaticType::String,
                    _ => return Err(format!("undefined field '{field}'")),
                },
                StaticType::Modifiers => match field {
                    "shift" | "option" | "command" | "control" | "caps_lock" | "fn" => {
                        StaticType::Bool
                    }
                    _ => return Err(format!("undefined field '{field}'")),
                },
                StaticType::Map(_, val_ty) => *val_ty,
                StaticType::Dyn => StaticType::Dyn,
                other => {
                    return Err(format!(
                        "undefined field '{field}' on type {}",
                        other.cel_name()
                    ));
                }
            };
            if sel.test {
                Ok(StaticType::Bool)
            } else {
                Ok(field_ty)
            }
        }
        Expr::List(list) => {
            let mut elem_ty: Option<StaticType> = None;
            for elem in &list.elements {
                let ty = validate_expr(elem, scope)?;
                elem_ty = Some(match elem_ty {
                    None => ty,
                    Some(prev) if prev == ty => prev,
                    Some(_) => StaticType::Dyn,
                });
            }
            Ok(StaticType::List(Box::new(
                elem_ty.unwrap_or(StaticType::Dyn),
            )))
        }
        Expr::Map(map) => {
            let mut key_ty: Option<StaticType> = None;
            let mut val_ty: Option<StaticType> = None;
            for entry in &map.entries {
                if let EntryExpr::MapEntry(me) = &entry.expr {
                    let kt = validate_expr(&me.key, scope)?;
                    let vt = validate_expr(&me.value, scope)?;
                    key_ty = Some(match key_ty {
                        None => kt,
                        Some(prev) if prev == kt => prev,
                        Some(_) => StaticType::Dyn,
                    });
                    val_ty = Some(match val_ty {
                        None => vt,
                        Some(prev) if prev == vt => prev,
                        Some(_) => StaticType::Dyn,
                    });
                }
            }
            Ok(StaticType::Map(
                Box::new(key_ty.unwrap_or(StaticType::Dyn)),
                Box::new(val_ty.unwrap_or(StaticType::Dyn)),
            ))
        }
        Expr::Struct(s) => {
            for entry in &s.entries {
                if let EntryExpr::StructField(sf) = &entry.expr {
                    validate_expr(&sf.value, scope)?;
                }
            }
            Ok(StaticType::Dyn)
        }
        Expr::Comprehension(comp) => {
            let range_ty = validate_expr(&comp.iter_range, scope)?;
            let (iter_ty, iter_val_ty) = match range_ty {
                StaticType::List(e) => (*e, StaticType::Dyn),
                StaticType::Map(k, v) => (*k, *v),
                StaticType::Modifiers => (StaticType::String, StaticType::Bool),
                _ => (StaticType::Dyn, StaticType::Dyn),
            };
            let accu_ty = validate_expr(&comp.accu_init, scope)?;
            let mut inner_scope = scope.clone();
            inner_scope.insert(comp.iter_var.clone(), iter_ty);
            if let Some(ref var2) = comp.iter_var2 {
                inner_scope.insert(var2.clone(), iter_val_ty);
            }
            inner_scope.insert(comp.accu_var.clone(), accu_ty.clone());

            validate_expr(&comp.loop_cond, &inner_scope)?;
            let step_ty = validate_expr(&comp.loop_step, &inner_scope)?;

            let mut result_scope = scope.clone();
            result_scope.insert(
                comp.accu_var.clone(),
                if accu_ty == StaticType::Dyn {
                    step_ty
                } else {
                    accu_ty
                },
            );
            validate_expr(&comp.result, &result_scope)
        }
        Expr::Call(call) => {
            let target_ty = match &call.target {
                Some(t) => Some(validate_expr(t, scope)?),
                None => None,
            };
            let mut arg_tys = Vec::with_capacity(call.args.len());
            for arg in &call.args {
                arg_tys.push(validate_expr(arg, scope)?);
            }

            if call.func_name == "matches" {
                let pattern_expr = if call.target.is_some() {
                    call.args.first()
                } else {
                    call.args.get(1)
                };
                if let Some(IdedExpr {
                    expr: Expr::Literal(LiteralValue::String(pattern)),
                    ..
                }) = pattern_expr
                {
                    let pat: &str = pattern.as_ref();
                    if let Err(err) = regex::Regex::new(pat) {
                        return Err(format!("invalid regex literal {pat:?}: {err}"));
                    }
                }
            }

            Ok(match call.func_name.as_str() {
                operators::LOGICAL_AND
                | operators::LOGICAL_OR
                | operators::LOGICAL_NOT
                | operators::NOT_STRICTLY_FALSE
                | operators::EQUALS
                | operators::NOT_EQUALS
                | operators::LESS
                | operators::LESS_EQUALS
                | operators::GREATER
                | operators::GREATER_EQUALS
                | operators::IN
                | "matches"
                | "startsWith"
                | "endsWith"
                | "contains"
                | "bool" => StaticType::Bool,
                operators::CONDITIONAL => {
                    if arg_tys.len() == 3 {
                        if arg_tys[1] == arg_tys[2] {
                            arg_tys[1].clone()
                        } else {
                            StaticType::Dyn
                        }
                    } else {
                        StaticType::Dyn
                    }
                }
                operators::INDEX => match arg_tys.first() {
                    Some(StaticType::Map(_, v)) => (**v).clone(),
                    Some(StaticType::Modifiers) => StaticType::Bool,
                    Some(StaticType::List(e)) => (**e).clone(),
                    _ => StaticType::Dyn,
                },
                "size" | "int" => StaticType::Int,
                "uint" => StaticType::UInt,
                "double" => StaticType::Double,
                "string" => StaticType::String,
                "bytes" => StaticType::Bytes,
                operators::ADD => arg_tys.first().cloned().unwrap_or(StaticType::Dyn),
                operators::SUBSTRACT
                | operators::MULTIPLY
                | operators::DIVIDE
                | operators::MODULO
                | operators::NEGATE => arg_tys.first().cloned().unwrap_or(StaticType::Dyn),
                _ => {
                    let _ = target_ty;
                    StaticType::Dyn
                }
            })
        }
    }
}

impl Config {
    pub fn route(
        &self,
        raw: &str,
        opener: &Opener,
        modifiers: Option<&HashMap<String, bool>>,
    ) -> Result<Decision, String> {
        if raw.len() > MAX_URL_BYTES {
            return Err("URL exceeds 64 KiB".to_string());
        }
        let parsed = Url::parse(raw).map_err(|_| "invalid URL".to_string())?;
        let scheme = parsed.scheme().to_ascii_lowercase();
        if scheme.is_empty() {
            return Err("invalid URL".to_string());
        }
        let host = parsed
            .host_str()
            .map(|h| {
                h.trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        if (scheme == "http" || scheme == "https") && host.is_empty() {
            return Err("web URL has no hostname".to_string());
        }

        // Match URLSearchParams: semicolons are data, malformed percent escapes
        // are preserved, and the first decoded value wins for duplicate keys.
        let mut query_map: HashMap<String, Value> = HashMap::new();
        if let Some(raw_query) = parsed.query() {
            for pair in raw_query.split('&') {
                if pair.is_empty() {
                    continue;
                }
                let (raw_key, raw_val) = match pair.split_once('=') {
                    Some((k, v)) => (k, v),
                    None => (pair, ""),
                };
                let key = decode_query_component(raw_key);
                query_map
                    .entry(key)
                    .or_insert_with(|| Value::from(decode_query_component(raw_val)));
            }
        }

        let path = extract_escaped_path(raw, &parsed, &host);
        let port = extract_explicit_port(raw)
            .or_else(|| parsed.port().map(|p| p.to_string()))
            .unwrap_or_default();

        let mut url_fields: HashMap<String, Value> = HashMap::new();
        url_fields.insert("scheme".to_string(), Value::from(scheme));
        url_fields.insert("host".to_string(), Value::from(host));
        url_fields.insert("port".to_string(), Value::from(port));
        url_fields.insert("path".to_string(), Value::from(path));
        url_fields.insert("full".to_string(), Value::from(raw.to_string()));
        url_fields.insert("query".to_string(), Value::from(query_map));

        let mut opener_fields: HashMap<String, Value> = HashMap::new();
        opener_fields.insert("name".to_string(), Value::from(opener.name.clone()));
        opener_fields.insert(
            "bundle_id".to_string(),
            Value::from(opener.bundle_id.clone()),
        );
        opener_fields.insert("path".to_string(), Value::from(opener.path.clone()));

        let mut mod_fields: HashMap<String, Value> = HashMap::new();
        for key in ["shift", "option", "command", "control", "caps_lock", "fn"] {
            let val = modifiers.and_then(|m| m.get(key)).copied().unwrap_or(false);
            mod_fields.insert(key.to_string(), Value::Bool(val));
        }

        let deadline = Deadline::after(EVAL_TIMEOUT);
        let mut ctx = Context::with_env(Arc::clone(&self.env));
        ctx.add_variable_from_value("url", Value::from(url_fields));
        ctx.add_variable_from_value("opener", Value::from(opener_fields));
        ctx.add_variable_from_value("modifiers", Value::from(mod_fields));
        ctx.set_interrupt(&deadline);

        for (i, program) in self.programs.iter().enumerate() {
            let rule = &self.file.rules[i];
            match program.execute(&ctx) {
                Ok(Value::Bool(true)) => {
                    return Ok(self.decision(&rule.browser, &rule.name, raw));
                }
                Ok(Value::Bool(false)) => {}
                Ok(_) => {
                    return Err(format!("rule {:?}: when must return bool", rule.name));
                }
                Err(err) => {
                    return Err(format_exec_error(&rule.name, err));
                }
            }
        }

        Ok(self.decision(&self.file.default_browser, "default", raw))
    }

    pub fn default_decision(&self, raw: &str) -> Decision {
        self.decision(&self.file.default_browser, "default", raw)
    }

    fn decision(&self, target: &str, rule: &str, raw: &str) -> Decision {
        let b = &self.file.browsers[target];
        let app_type = if !b.app_type.is_empty() {
            b.app_type.clone()
        } else if Path::new(&b.app).is_absolute() {
            "path".to_string()
        } else if b.app.matches('.').count() >= 2 && !b.app.contains(' ') {
            "bundleId".to_string()
        } else {
            "appName".to_string()
        };
        let args = b.args.iter().map(|a| a.replace("%URL%", raw)).collect();
        Decision {
            rule: rule.to_string(),
            target: target.to_string(),
            browser: BrowserConfig {
                name: b.app.clone(),
                app_type,
                open_in_background: b.open_in_background,
                profile: b.profile.clone(),
                args,
                url: raw.to_string(),
            },
        }
    }
}

fn format_exec_error(rule_name: &str, err: ExecutionError) -> String {
    match err {
        ExecutionError::NoSuchKey(k) => format!("rule {rule_name:?}: no such key: {k}"),
        ExecutionError::IterationBudgetExceeded { limit } => {
            format!(
                "rule {rule_name:?}: cost limit exceeded (iteration budget of {limit} exceeded)"
            )
        }
        ExecutionError::Interrupted => {
            format!("rule {rule_name:?}: cost limit exceeded (operation interrupted)")
        }
        other => format!("rule {rule_name:?}: {other}"),
    }
}

fn extract_escaped_path(raw: &str, parsed: &Url, host: &str) -> String {
    let raw_path = match raw.split_once(':') {
        Some((_, after_scheme)) => {
            if let Some(after_slashes) = after_scheme.strip_prefix("//") {
                let authority_end = after_slashes
                    .find(['/', '?', '#'])
                    .unwrap_or(after_slashes.len());
                let tail = &after_slashes[authority_end..];
                if tail.starts_with('/') {
                    let end = tail.find(['?', '#']).unwrap_or(tail.len());
                    Some(&tail[..end])
                } else {
                    Some("")
                }
            } else if after_scheme.starts_with('/') {
                let end = after_scheme.find(['?', '#']).unwrap_or(after_scheme.len());
                Some(&after_scheme[..end])
            } else {
                None
            }
        }
        None => None,
    };

    let mut path = match raw_path {
        Some(p) => escape_raw_path(p),
        None => parsed.path().to_string(),
    };
    if path.is_empty() && !host.is_empty() {
        path = "/".to_string();
    }
    path
}

fn escape_raw_path(raw_path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = raw_path.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && hex_val(bytes[i + 1]).is_some()
            && hex_val(bytes[i + 2]).is_some()
        {
            out.push('%');
            out.push(bytes[i + 1] as char);
            out.push(bytes[i + 2] as char);
            i += 3;
            continue;
        }
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
            )
        {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        i += 1;
    }
    out
}

fn extract_explicit_port(raw: &str) -> Option<String> {
    let (_, rest) = raw.split_once("://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    let port = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (_, after) = after_bracket.split_once(']')?;
        after.strip_prefix(':')?
    } else {
        let (_, p) = host_port.rsplit_once(':')?;
        p
    };
    if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
        Some(port.to_string())
    } else {
        None
    }
}

pub fn decode_query_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 < bytes.len() {
                    if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                        out.push((hi << 4) | lo);
                        i += 3;
                        continue;
                    }
                }
                out.push(b'%');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rejects_invalid_configuration_before_loading() {
        let cases = [
            (
                "unknown option",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[options]
keep_runinng=true"#,
                "keep_runinng",
            ),
            (
                "missing default target",
                r#"default_browser="missing""#,
                "default_browser",
            ),
            (
                "missing app",
                r#"default_browser="chrome"
[browsers.chrome]
profile="Work""#,
                "app is required",
            ),
            (
                "recursive default",
                r#"default_browser="self"
[browsers.self]
app="Finicky""#,
                "back to Finicky",
            ),
            (
                "unknown target",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="work"
when="true"
browser="missing""#,
                "unknown browser",
            ),
            (
                "unknown CEL URL field",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="typo"
when='url.hots == "example.com"'
browser="chrome""#,
                "hots",
            ),
            (
                "unknown CEL opener field",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="typo-opener"
when='opener.bundle == "x"'
browser="chrome""#,
                "bundle",
            ),
            (
                "unknown CEL modifier field",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="typo-mod"
when='modifiers.shfit'
browser="chrome""#,
                "shfit",
            ),
            (
                "non boolean expression",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="wrong-type"
when="url.host"
browser="chrome""#,
                "must return bool",
            ),
            (
                "invalid regex",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="bad-regex"
when='url.host.matches("[")'
browser="chrome""#,
                "bad-regex",
            ),
            (
                "duplicate rule names",
                r#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="same"
when="true"
browser="chrome"
[[rules]]
name="same"
when="false"
browser="chrome""#,
                "unique",
            ),
            (
                "check_for_updates rejected",
                r#"default_browser="chrome"
[options]
check_for_updates=true
[browsers.chrome]
app="Google Chrome""#,
                "check_for_updates must be false",
            ),
        ];

        for (name, body, want) in cases {
            let err = match parse(body.as_bytes()) {
                Ok(_) => panic!("case {name}: expected error containing {want:?}, got Ok"),
                Err(e) => e,
            };
            assert!(
                err.contains(want),
                "case {name}: error={err:?}, want containing {want:?}"
            );
        }
    }

    #[test]
    fn test_routes_parsed_urls_in_order_without_changing_the_forwarded_url() {
        let cfg = parse(
            br#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[browsers.work]
app="Google Chrome"
profile="Work"
open_in_background=false
[browsers.gov]
app="Google Chrome"
profile="Gov"
[[rules]]
name="commercial-exception"
browser="work"
when='url.host == "staging-fed.dog" || url.host.endsWith(".staging-fed.dog")'
[[rules]]
name="gov"
browser="gov"
when='url.host.endsWith(".fed.dog") || (url.host == "accounts.google.com" && "idpid" in url.query && url.query["idpid"] == "C03lf3ewa")'
[[rules]]
name="github"
browser="work"
when='url.host == "github.com" && url.path.matches("(?i)^/(datadog|ddoghq|ddoghq-sandbox)(/|$)")'
[[rules]]
name="dot-segments"
browser="work"
when='url.path == "/a/../b" || url.path == "/a/./b"'
[[rules]]
name="escaped-space"
browser="work"
when='url.path == "/a%20b/c"'
[[rules]]
name="empty-path-root"
browser="work"
when='url.host == "empty-path.example" && url.path == "/"'
[[rules]]
name="opener"
browser="work"
when='opener.bundle_id == "com.example.work" || modifiers.shift'
"#,
        )
        .unwrap();

        struct Case {
            name: &'static str,
            raw: &'static str,
            profile: &'static str,
            rule: &'static str,
            opener: Opener,
            shift: bool,
        }
        let cases = [
            Case {
                name: "commercial exception before government",
                raw: "https://vault.staging-fed.dog/",
                profile: "Work",
                rule: "commercial-exception",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "government host",
                raw: "https://vault.us1.fed.dog/",
                profile: "Gov",
                rule: "gov",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "decoded first query value",
                raw: "https://accounts.google.com/?idpid=C03lf3ewa&idpid=other",
                profile: "Gov",
                rule: "gov",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "later query values do not override first",
                raw: "https://accounts.google.com/?idpid=other&idpid=C03lf3ewa",
                profile: "",
                rule: "default",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "semicolon in RelayState does not hide the IdP",
                raw: "https://accounts.google.com/?idpid=C03lf3ewa&RelayState=a;b",
                profile: "Gov",
                rule: "gov",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "malformed percent escape in another value is preserved",
                raw: "https://accounts.google.com/?idpid=C03lf3ewa&RelayState=%broken",
                profile: "Gov",
                rule: "gov",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "encoded query key is decoded",
                raw: "https://accounts.google.com/?%69dpid=C03lf3ewa",
                profile: "Gov",
                rule: "gov",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "absent query is safe",
                raw: "https://accounts.google.com/",
                profile: "",
                rule: "default",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "normalized hostname and case insensitive org",
                raw: "HTTPS://GITHUB.COM/DDOGHQ/repo?token=TEST_SECRET",
                profile: "Work",
                rule: "github",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "organization boundary",
                raw: "https://github.com/ddoghq-other/repo",
                profile: "",
                rule: "default",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "encoded path retains JavaScript pathname semantics",
                raw: "https://github.com/%64doghq/repo",
                profile: "",
                rule: "default",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "dot-dot segment preserved in url.path",
                raw: "https://example.com/a/../b",
                profile: "Work",
                rule: "dot-segments",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "dot-dot segment with query and fragment preserved",
                raw: "https://example.com/a/../b?k=v#frag",
                profile: "Work",
                rule: "dot-segments",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "single-dot segment preserved in url.path",
                raw: "https://example.com/a/./b",
                profile: "Work",
                rule: "dot-segments",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "dot-dot segment does not normalize into github org",
                raw: "https://github.com/other/../ddoghq/repo",
                profile: "",
                rule: "default",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "escaped path space preserved",
                raw: "https://example.com/a%20b/c",
                profile: "Work",
                rule: "escaped-space",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "raw space in path escaped like Go EscapedPath",
                raw: "https://example.com/a b/c",
                profile: "Work",
                rule: "escaped-space",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "empty hierarchical path becomes root slash",
                raw: "https://empty-path.example",
                profile: "Work",
                rule: "empty-path-root",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "empty hierarchical path with query becomes root slash",
                raw: "https://empty-path.example?k=1",
                profile: "Work",
                rule: "empty-path-root",
                opener: Opener::default(),
                shift: false,
            },
            Case {
                name: "opener context",
                raw: "https://example.com/",
                profile: "Work",
                rule: "opener",
                opener: Opener {
                    bundle_id: "com.example.work".to_string(),
                    ..Default::default()
                },
                shift: false,
            },
            Case {
                name: "modifier context",
                raw: "https://example.com/",
                profile: "Work",
                rule: "opener",
                opener: Opener::default(),
                shift: true,
            },
            Case {
                name: "personal fallback has no profile",
                raw: "https://example.com/",
                profile: "",
                rule: "default",
                opener: Opener::default(),
                shift: false,
            },
        ];

        for tc in cases {
            let mut mods = HashMap::new();
            if tc.shift {
                mods.insert("shift".to_string(), true);
            }
            let got = cfg.route(tc.raw, &tc.opener, Some(&mods)).unwrap();
            assert_eq!(
                (
                    got.browser.profile.as_str(),
                    got.rule.as_str(),
                    got.browser.url.as_str(),
                ),
                (tc.profile, tc.rule, tc.raw),
                "case {}: decision={got:?}",
                tc.name
            );
        }
    }

    #[test]
    fn test_runtime_errors_identify_the_rule_and_respect_cost_limits() {
        let mut big_query = String::from("https://example.com/?");
        for i in 0..1000 {
            big_query.push_str(&format!("k{i}=1&"));
        }
        let cases = [
            (
                "missing map key",
                r#"url.query["required"] == "yes""#,
                "https://example.com/",
                "no such key",
            ),
            (
                "bounded nested comprehension",
                "url.query.all(k, url.query.all(j, size(k) + size(j) >= 0))",
                big_query.as_str(),
                "cost limit",
            ),
        ];

        for (name, expression, raw, want) in cases {
            let body = format!(
                "default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\n[[rules]]\nname=\"bounded-rule\"\nbrowser=\"chrome\"\nwhen='''{expression}'''\n"
            );
            let cfg = parse(body.as_bytes()).unwrap();
            let err = cfg
                .route(raw, &Opener::default(), None)
                .expect_err(&format!("case {name}: expected runtime error"));
            assert!(
                err.contains("bounded-rule") && err.contains(want),
                "case {name}: error={err:?}, want rule name and {want:?}"
            );
        }
    }
}
