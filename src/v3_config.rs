//! Importing the settings of a NanoCloud v3 installation (MG-7).
//!
//! v3 was configured in PHP: `config/local.php` holds assignments such as
//! `$STORAGE_ROOT = '/srv/files';` that override `config/defaults.php`.
//! This module reads those assignments *without running PHP* ([`parse`])
//! and works out what each one means for v4 ([`plan`]): a `config.toml`
//! value, a runtime setting, or nothing (with the reason).
//!
//! Only the forms the v3 example file uses are understood: literals
//! (`true`, `10`, `0755`, `'text'`, `null`), `__DIR__`, `dirname(...)`,
//! `sys_get_temp_dir()` and `.` concatenation. Anything else is reported
//! back as "not understood", never guessed at.

use std::path::{Path, PathBuf};

use crate::{db::settings, perms::Permissions};

/// A PHP value, as far as v3's configuration uses them.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

/// One `$NAME = value;` statement of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    /// 1-based line of the statement.
    pub line: usize,
    /// The variable name without `$`.
    pub name: String,
    pub value: Value,
    /// The statement as written, on one line.
    pub text: String,
}

/// A statement that is not a readable assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub line: usize,
    /// The statement's source text, on one line.
    pub text: String,
}

/// The contents of a v3 `local.php`.
#[derive(Debug, Default, PartialEq)]
pub struct V3Config {
    /// In file order (a later assignment to the same name wins, as in PHP).
    pub assignments: Vec<Assignment>,
    pub unreadable: Vec<Unreadable>,
}

/// Reads the assignments of a v3 `local.php`.
///
/// `dir` is the directory the file is in, the value of `__DIR__`; it should
/// be absolute, so the paths built from it are.
pub fn parse(source: &str, dir: &Path) -> V3Config {
    let mut config = V3Config::default();
    // Line and source offset of the last unreadable statement.
    let mut unreadable_start: Option<(usize, usize)> = None;
    for statement in statements(&tokenize(source)) {
        let first = &statement.tokens[0];
        // `declare(strict_types=1);` and the like configure PHP, not v3.
        if matches!(&first.kind, Kind::Word(word) if word.eq_ignore_ascii_case("declare")) {
            continue;
        }
        match assignment(statement.tokens, dir) {
            Some((name, value)) => config.assignments.push(Assignment {
                line: first.line,
                name,
                value,
                text: one_line(&source[statement.start..statement.end]),
            }),
            None => {
                // Several statements on one line (`if (…) { $A = f(); }`)
                // are reported together.
                let start = match unreadable_start {
                    Some((line, start)) if line == first.line => {
                        config.unreadable.pop();
                        start
                    }
                    _ => statement.start,
                };
                unreadable_start = Some((first.line, start));
                config.unreadable.push(Unreadable {
                    line: first.line,
                    text: one_line(&source[start..statement.end]),
                });
            }
        }
    }
    config
}

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// `$NAME`
    Variable(String),
    /// A name: `true`, `__DIR__`, `dirname`, ...
    Word(String),
    Int(i64),
    Float(f64),
    Str(String),
    /// A punctuation character: `= ; . , ( ) -`, or anything unexpected.
    Symbol(char),
    /// A token that cannot be evaluated safely, e.g. a double-quoted string
    /// with `$variables` in it.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq)]
struct Token {
    kind: Kind,
    line: usize,
    /// Byte range in the source.
    start: usize,
    end: usize,
}

/// Splits PHP source into tokens, dropping whitespace, comments and the
/// `<?php` / `?>` tags.
fn tokenize(source: &str) -> Vec<Token> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0;
    let line_at = |pos: usize| source[..pos].matches('\n').count() + 1;

    while pos < bytes.len() {
        let start = pos;
        let rest = &source[pos..];
        let c = rest.chars().next().unwrap_or_default();

        if c.is_whitespace() {
            pos += c.len_utf8();
            continue;
        }
        // Comments: `// …`, `# …` (but not `#[attribute]`), `/* … */`.
        if rest.starts_with("//") || (c == '#' && !rest.starts_with("#[")) {
            pos += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("/*") {
            pos += rest.find("*/").map_or(rest.len(), |end| end + 2);
            continue;
        }
        if rest.starts_with("<?php") {
            pos += "<?php".len();
            continue;
        }
        if rest.starts_with("?>") {
            break;
        }

        let kind = if c == '$' {
            let name = identifier(&rest[1..]);
            pos += 1 + name.len();
            if name.is_empty() {
                Kind::Symbol('$')
            } else {
                Kind::Variable(name.to_owned())
            }
        } else if c == '_' || c.is_ascii_alphabetic() {
            let name = identifier(rest);
            pos += name.len();
            Kind::Word(name.to_owned())
        } else if c.is_ascii_digit() {
            let (kind, len) = number(rest);
            pos += len;
            kind
        } else if c == '\'' || c == '"' {
            let (kind, len) = string(rest);
            pos += len;
            kind
        } else {
            pos += c.len_utf8();
            Kind::Symbol(c)
        };
        tokens.push(Token {
            kind,
            line: line_at(start),
            start,
            end: pos,
        });
    }
    tokens
}

/// The PHP identifier at the start of `text` (possibly empty).
fn identifier(text: &str) -> &str {
    let len = text
        .find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
        .unwrap_or(text.len());
    &text[..len]
}

/// The number at the start of `text` (which starts with a digit) and its
/// length. PHP integers: `10`, `1_000`, `0755` / `0o755` (octal), `0x1F`,
/// `0b11`; floats: `1.5`.
fn number(text: &str) -> (Kind, usize) {
    let len = text
        .find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
        .unwrap_or(text.len());
    let mut word = text[..len].replace('_', "");
    let mut total = len;

    // A fraction: digits, '.', digits. (A '.' not followed by a digit is
    // the concatenation operator.)
    let after = &text[len..];
    if word.bytes().all(|b| b.is_ascii_digit())
        && after.starts_with('.')
        && after[1..].starts_with(|c: char| c.is_ascii_digit())
    {
        let fraction = identifier(&after[1..]);
        word = format!("{word}.{fraction}");
        total += 1 + fraction.len();
        return (word.parse().map_or(Kind::Unsupported, Kind::Float), total);
    }

    let lower = word.to_ascii_lowercase();
    let parsed = if let Some(hex) = lower.strip_prefix("0x") {
        i64::from_str_radix(hex, 16)
    } else if let Some(binary) = lower.strip_prefix("0b") {
        i64::from_str_radix(binary, 2)
    } else if let Some(octal) = lower.strip_prefix("0o") {
        i64::from_str_radix(octal, 8)
    } else if lower.len() > 1 && lower.starts_with('0') {
        i64::from_str_radix(&lower[1..], 8)
    } else {
        lower.parse()
    };
    (parsed.map_or(Kind::Unsupported, Kind::Int), total)
}

/// The quoted string at the start of `text` and its length.
fn string(text: &str) -> (Kind, usize) {
    let quote = text.chars().next().unwrap_or('\'');
    let mut value = String::new();
    let mut interpolates = false;
    let mut chars = text.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        match c {
            c if c == quote => {
                let kind = if interpolates {
                    Kind::Unsupported
                } else {
                    Kind::Str(value)
                };
                return (kind, at + 1);
            }
            '\\' => {
                let Some((_, next)) = chars.next() else { break };
                match (quote, next) {
                    // Single quotes only know these two escapes.
                    ('\'', '\'' | '\\') => value.push(next),
                    ('\'', _) => {
                        value.push('\\');
                        value.push(next);
                    }
                    (_, 'n') => value.push('\n'),
                    (_, 't') => value.push('\t'),
                    (_, 'r') => value.push('\r'),
                    (_, '\\' | '"' | '$') => value.push(next),
                    // Octal, hex and unicode escapes: rare in a config file.
                    _ => interpolates = true,
                }
            }
            // `"$var"` and `"{$var}"` insert variables.
            '$' if quote == '"' => {
                interpolates = true;
                value.push(c);
            }
            _ => value.push(c),
        }
    }
    // Unterminated: the rest of the file is the string.
    (Kind::Unsupported, text.len())
}

// ---------------------------------------------------------------------------
// Statements and expressions
// ---------------------------------------------------------------------------

/// Tokens up to (not including) a `;`, with the source range they span.
struct Statement<'a> {
    tokens: &'a [Token],
    start: usize,
    end: usize,
}

fn statements(tokens: &[Token]) -> Vec<Statement<'_>> {
    tokens
        .split_inclusive(|token| token.kind == Kind::Symbol(';'))
        .filter_map(|tokens| {
            let body = match tokens.split_last() {
                Some((last, body)) if last.kind == Kind::Symbol(';') => body,
                _ => tokens,
            };
            let (first, last) = (tokens.first()?, tokens.last()?);
            (!body.is_empty()).then_some(Statement {
                tokens: body,
                start: first.start,
                end: last.end,
            })
        })
        .collect()
}

/// `$NAME = expression`, evaluated.
fn assignment(tokens: &[Token], dir: &Path) -> Option<(String, Value)> {
    let [first, equals, rest @ ..] = tokens else {
        return None;
    };
    let Kind::Variable(name) = &first.kind else {
        return None;
    };
    if equals.kind != Kind::Symbol('=') {
        return None;
    }
    let mut parser = Expression {
        tokens: rest,
        pos: 0,
        dir,
    };
    let value = parser.concatenation()?;
    // Everything must have been used: `$A = 1 + 2` is not understood.
    (parser.pos == rest.len()).then(|| (name.clone(), value))
}

/// Evaluates the small expression language of v3 config files.
struct Expression<'a> {
    tokens: &'a [Token],
    pos: usize,
    /// `__DIR__`.
    dir: &'a Path,
}

impl Expression<'_> {
    fn next(&mut self) -> Option<&Kind> {
        let token = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(&token.kind)
    }

    fn peek_is(&self, symbol: char) -> bool {
        self.tokens
            .get(self.pos)
            .is_some_and(|token| token.kind == Kind::Symbol(symbol))
    }

    fn expect(&mut self, symbol: char) -> Option<()> {
        (self.next()? == &Kind::Symbol(symbol)).then_some(())
    }

    /// `term ('.' term)*`; a `.` joins the terms' text, as in PHP.
    fn concatenation(&mut self) -> Option<Value> {
        let first = self.term()?;
        if !self.peek_is('.') {
            return Some(first);
        }
        let mut text = text_of(&first)?;
        while self.peek_is('.') {
            self.pos += 1;
            text.push_str(&text_of(&self.term()?)?);
        }
        Some(Value::Str(text))
    }

    fn term(&mut self) -> Option<Value> {
        match self.next()?.clone() {
            Kind::Int(n) => Some(Value::Int(n)),
            Kind::Float(n) => Some(Value::Float(n)),
            Kind::Str(text) => Some(Value::Str(text)),
            Kind::Symbol('-') => match self.next()? {
                Kind::Int(n) => Some(Value::Int(-n)),
                Kind::Float(n) => Some(Value::Float(-n)),
                _ => None,
            },
            Kind::Symbol('(') => {
                let value = self.concatenation()?;
                self.expect(')')?;
                Some(value)
            }
            Kind::Word(word) => self.word(&word),
            _ => None,
        }
    }

    /// Constants and the few functions v3's config files call.
    fn word(&mut self, word: &str) -> Option<Value> {
        match word.to_ascii_lowercase().as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            "null" => Some(Value::Null),
            // Magic constants are case-insensitive, too.
            "__dir__" => Some(Value::Str(path_text(self.dir))),
            "dirname" => {
                self.expect('(')?;
                let path = text_of(&self.concatenation()?)?;
                let levels = if self.peek_is(',') {
                    self.pos += 1;
                    match self.next()? {
                        Kind::Int(n @ 1..=32) => *n,
                        _ => return None,
                    }
                } else {
                    1
                };
                self.expect(')')?;
                Some(Value::Str(dirname(&path, levels)))
            }
            "sys_get_temp_dir" => {
                self.expect('(')?;
                self.expect(')')?;
                Some(Value::Str(path_text(&std::env::temp_dir())))
            }
            _ => None,
        }
    }
}

/// A value as PHP's `.` converts it to text (only the clear-cut cases).
fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Str(text) => Some(text.clone()),
        Value::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

/// PHP's `dirname($path, $levels)`: the root stays the root.
fn dirname(path: &str, levels: i64) -> String {
    let mut path = Path::new(path);
    for _ in 0..levels {
        path = path.parent().unwrap_or(path);
    }
    path_text(path)
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `text` with every run of whitespace (newlines included) as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// What the settings mean for v4
// ---------------------------------------------------------------------------

/// The v4 changes that importing a v3 configuration makes.
#[derive(Debug, Default, PartialEq)]
pub struct Import {
    /// `storage_dir` for `config.toml`.
    pub storage_dir: Option<PathBuf>,
    pub read_only: Option<bool>,
    /// Bytes per second for each download (v3's limit was per download).
    pub download_rate_limit_per_download: Option<u64>,
    pub upload_stale_hours: Option<u64>,
    /// Operations v3 switched off: removed from what new accounts and
    /// public visitors may do.
    pub disabled: Permissions,
    /// What happens to each line, for the user.
    pub report: Vec<ReportLine>,
}

impl Import {
    /// Whether anything is to be changed in v4.
    pub fn changes_anything(&self) -> bool {
        self.storage_dir.is_some() || self.settings_change_anything()
    }

    /// Whether any runtime setting (database) is to be changed.
    pub fn settings_change_anything(&self) -> bool {
        self.read_only.is_some()
            || self.download_rate_limit_per_download.is_some()
            || self.upload_stale_hours.is_some()
            || self.disabled != Permissions::NONE
    }
}

/// What became of one line of the v3 file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportLine {
    pub line: usize,
    /// The statement as written (`$READ_ONLY = true;`).
    pub v3: String,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Carried over; the text says how.
    Imported(String),
    /// v4 has no such setting; the text says why it is not needed.
    NotNeeded(String),
    /// Not carried over: the value is unusable or the line not understood.
    Skipped(String),
}

/// Works out what each v3 setting means for v4.
pub fn plan(config: &V3Config) -> Import {
    let mut import = Import::default();
    for assignment in &config.assignments {
        let outcome = apply(&mut import, assignment);
        import.report.push(ReportLine {
            line: assignment.line,
            v3: assignment.text.clone(),
            outcome,
        });
    }
    for unreadable in &config.unreadable {
        import.report.push(ReportLine {
            line: unreadable.line,
            v3: unreadable.text.clone(),
            outcome: Outcome::Skipped("not understood; carry it over by hand".into()),
        });
    }
    import.report.sort_by_key(|line| line.line);
    import
}

const MIB: f64 = 1024.0 * 1024.0;

/// Records `assignment` in `import` and says what became of it.
fn apply(import: &mut Import, assignment: &Assignment) -> Outcome {
    use Outcome::{Imported, NotNeeded, Skipped};
    let value = &assignment.value;

    match assignment.name.as_str() {
        "STORAGE_ROOT" => match value {
            Value::Str(path) if Path::new(path).is_absolute() => {
                let message = format!("config.toml: storage_dir = {}", toml_string(path));
                import.storage_dir = Some(PathBuf::from(path));
                Imported(message)
            }
            Value::Str(_) => Skipped("not an absolute path; set storage_dir by hand".into()),
            _ => Skipped("expected a path".into()),
        },
        "DOWNLOAD_RATE_LIMIT_MB" => {
            let megabytes = match *value {
                Value::Int(n) if n >= 0 => n as f64,
                Value::Float(n) if n >= 0.0 && n.is_finite() => n,
                _ => return Skipped("expected a number of MB/s, 0 or more".into()),
            };
            // v3 counted MB as MiB (`* 1024 * 1024`).
            let bytes = (megabytes * MIB).round() as u64;
            import.download_rate_limit_per_download = Some(bytes);
            if bytes == 0 {
                Imported("downloads are not limited".into())
            } else {
                Imported(format!("each download at most {megabytes} MB/s"))
            }
        }
        "CHUNK_STALE_HOURS" => match *value {
            Value::Int(hours)
                if u64::try_from(hours)
                    .is_ok_and(|hours| settings::UPLOAD_STALE_HOURS_RANGE.contains(&hours)) =>
            {
                import.upload_stale_hours = u64::try_from(hours).ok();
                Imported(format!(
                    "unfinished uploads are cancelled after {hours} hours without progress"
                ))
            }
            _ => Skipped(format!(
                "expected a number of hours from {} to {}",
                settings::UPLOAD_STALE_HOURS_RANGE.start(),
                settings::UPLOAD_STALE_HOURS_RANGE.end()
            )),
        },
        "READ_ONLY" => match *value {
            Value::Bool(read_only) => {
                import.read_only = Some(read_only);
                if read_only {
                    Imported("read-only mode on (administrators can still change files)".into())
                } else {
                    Imported("read-only mode off".into())
                }
            }
            _ => Skipped("expected true or false".into()),
        },
        name @ ("UPLOAD_ENABLED" | "DELETE_ENABLED" | "RENAME_ENABLED" | "MOVE_ENABLED") => {
            let (field, what) = match name {
                "UPLOAD_ENABLED" => (&mut import.disabled.upload, "upload or create folders"),
                "DELETE_ENABLED" => (&mut import.disabled.delete, "delete"),
                "RENAME_ENABLED" => (&mut import.disabled.rename, "rename"),
                _ => (&mut import.disabled.move_, "move"),
            };
            match *value {
                Value::Bool(false) => {
                    *field = true;
                    Imported(format!(
                        "new accounts and public visitors may not {what} (an admin can \
                         still allow it per account)"
                    ))
                }
                // A later `true` undoes an earlier `false`, as in PHP.
                Value::Bool(true) => {
                    *field = false;
                    NotNeeded(
                        "in v4, each account has its own permissions (admin console → Users)"
                            .into(),
                    )
                }
                _ => Skipped("expected true or false".into()),
            }
        }
        "DIR_PERMISSIONS" | "FILE_PERMISSIONS" => NotNeeded(
            "v4 creates files and folders with the default permissions of the user it runs \
             as (its umask)"
                .into(),
        ),
        "FILE_OWNER" | "FILE_GROUP" => NotNeeded(
            "files belong to the user NanoCloud runs as; run it as the owner you want".into(),
        ),
        "CHUNK_TEMP_DIR" => NotNeeded(
            "v4 keeps unfinished uploads in the storage's own .nanocloud folder, on the same \
             disk as the files"
                .into(),
        ),
        _ => Skipped("not a NanoCloud v3 setting".into()),
    }
}

/// `text` as a TOML string literal (quoted and escaped).
pub fn toml_string(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "/var/www/nanocloud/config";

    fn values(source: &str) -> Vec<(String, Value)> {
        let config = parse(source, Path::new(DIR));
        assert_eq!(config.unreadable, [], "{source}");
        config
            .assignments
            .into_iter()
            .map(|a| (a.name, a.value))
            .collect()
    }

    fn value(source: &str) -> Value {
        let mut all = values(&format!("<?php\n$X = {source};\n"));
        assert_eq!(all.len(), 1);
        all.remove(0).1
    }

    #[test]
    fn literals() {
        assert_eq!(value("true"), Value::Bool(true));
        assert_eq!(value("FALSE"), Value::Bool(false));
        assert_eq!(value("null"), Value::Null);
        assert_eq!(value("10"), Value::Int(10));
        assert_eq!(value("1_000"), Value::Int(1000));
        assert_eq!(value("-3"), Value::Int(-3));
        assert_eq!(value("0755"), Value::Int(0o755));
        assert_eq!(value("0o644"), Value::Int(0o644));
        assert_eq!(value("0x1F"), Value::Int(31));
        assert_eq!(value("2.5"), Value::Float(2.5));
        assert_eq!(value("'it\\'s'"), Value::Str("it's".into()));
        assert_eq!(value(r"'C:\files'"), Value::Str(r"C:\files".into()));
        assert_eq!(value("\"tab\\there\""), Value::Str("tab\there".into()));
    }

    #[test]
    fn paths_built_from_the_config_folder() {
        assert_eq!(
            value("dirname(__DIR__) . '/storage'"),
            Value::Str("/var/www/nanocloud/storage".into())
        );
        assert_eq!(
            value("dirname(__DIR__, 2) . '/files'"),
            Value::Str("/var/www/files".into())
        );
        assert_eq!(
            value("__DIR__ . \"/../storage\""),
            Value::Str("/var/www/nanocloud/config/../storage".into())
        );
        assert_eq!(value("dirname('/')"), Value::Str("/".into()));
        assert_eq!(value("'/srv' . '/' . 2024"), Value::Str("/srv/2024".into()));
    }

    #[test]
    fn comments_and_php_noise_are_ignored() {
        let source = "<?php\n/**\n * $IGNORED = 1;\n */\ndeclare(strict_types=1);\n\
                      // $STORAGE_ROOT = '/no';\n# $READ_ONLY = true;\n\
                      $READ_ONLY = /* inline */ true; // trailing\n\
                      $MOVE_ENABLED=false;$DELETE_ENABLED = false;\n?>\n$AFTER = 1;";
        assert_eq!(
            values(source),
            [
                ("READ_ONLY".into(), Value::Bool(true)),
                ("MOVE_ENABLED".into(), Value::Bool(false)),
                ("DELETE_ENABLED".into(), Value::Bool(false)),
            ]
        );
    }

    #[test]
    fn what_cannot_be_evaluated_is_reported_with_its_line() {
        let source = "<?php\n$A = getenv('ROOT');\n$B = \"$HOME/files\";\n\
                      $C = 1 + 2;\n$D = 'ok';\nif (true) { $E = 1; }\n";
        let config = parse(source, Path::new(DIR));
        assert_eq!(
            config.assignments,
            [Assignment {
                line: 5,
                name: "D".into(),
                value: Value::Str("ok".into()),
                text: "$D = 'ok';".into(),
            }]
        );
        let lines: Vec<_> = config.unreadable.iter().map(|u| u.line).collect();
        assert_eq!(lines, [2, 3, 4, 6]);
        assert_eq!(config.unreadable[0].text, "$A = getenv('ROOT');");
        assert_eq!(config.unreadable[3].text, "if (true) { $E = 1; }");
    }

    #[test]
    fn the_v3_example_file_sets_nothing() {
        let example = include_str!("../legacy/config/local.php.example");
        assert_eq!(parse(example, Path::new(DIR)), V3Config::default());
    }

    #[test]
    fn the_v3_defaults_file_is_fully_understood() {
        let defaults = include_str!("../legacy/config/defaults.php");
        let config = parse(defaults, Path::new(DIR));
        assert_eq!(config.unreadable, []);
        let import = plan(&config);
        assert!(
            import
                .report
                .iter()
                .all(|line| !matches!(line.outcome, Outcome::Skipped(_))),
            "{:#?}",
            import.report
        );
        assert_eq!(
            import.storage_dir.as_deref(),
            Some(Path::new("/var/www/nanocloud/storage"))
        );
    }

    #[test]
    fn a_typical_configuration_is_mapped() {
        let source = "<?php\n$STORAGE_ROOT = '/srv/nanocloud';\n$DOWNLOAD_RATE_LIMIT_MB = 10;\n\
                      $CHUNK_STALE_HOURS = 4;\n$READ_ONLY = true;\n$UPLOAD_ENABLED = false;\n\
                      $DELETE_ENABLED = false;\n$RENAME_ENABLED = true;\n$FILE_OWNER = 'www-data';\n";
        let import = plan(&parse(source, Path::new(DIR)));
        assert_eq!(
            import.storage_dir.as_deref(),
            Some(Path::new("/srv/nanocloud"))
        );
        assert_eq!(
            import.download_rate_limit_per_download,
            Some(10 * 1024 * 1024)
        );
        assert_eq!(import.upload_stale_hours, Some(4));
        assert_eq!(import.read_only, Some(true));
        assert_eq!(
            import.disabled,
            Permissions {
                upload: true,
                delete: true,
                ..Permissions::NONE
            }
        );
        let outcomes: Vec<_> = import.report.iter().map(|line| &line.outcome).collect();
        assert!(matches!(outcomes[6], Outcome::NotNeeded(_)));
        assert!(matches!(outcomes[7], Outcome::NotNeeded(_)));
        assert_eq!(import.report[0].v3, "$STORAGE_ROOT = '/srv/nanocloud';");
        assert!(import.changes_anything());
    }

    #[test]
    fn unusable_values_are_skipped() {
        let source = "<?php\n$STORAGE_ROOT = 'relative/dir';\n$DOWNLOAD_RATE_LIMIT_MB = -1;\n\
                      $CHUNK_STALE_HOURS = 0;\n$READ_ONLY = 'yes';\n$SOMETHING_ELSE = 1;\n";
        let import = plan(&parse(source, Path::new(DIR)));
        assert!(!import.changes_anything());
        assert!(
            import
                .report
                .iter()
                .all(|line| matches!(line.outcome, Outcome::Skipped(_)))
        );
    }

    #[test]
    fn the_last_assignment_wins() {
        let source = "<?php\n$UPLOAD_ENABLED = false;\n$UPLOAD_ENABLED = true;\n\
                      $STORAGE_ROOT = '/a';\n$STORAGE_ROOT = '/b';\n";
        let import = plan(&parse(source, Path::new(DIR)));
        assert_eq!(import.disabled, Permissions::NONE);
        assert_eq!(import.storage_dir.as_deref(), Some(Path::new("/b")));
    }

    #[test]
    fn fractional_and_zero_rate_limits() {
        let import = plan(&parse(
            "<?php $DOWNLOAD_RATE_LIMIT_MB = 0.5;",
            Path::new(DIR),
        ));
        assert_eq!(import.download_rate_limit_per_download, Some(512 * 1024));
        let import = plan(&parse("<?php $DOWNLOAD_RATE_LIMIT_MB = 0;", Path::new(DIR)));
        assert_eq!(import.download_rate_limit_per_download, Some(0));
    }

    #[test]
    fn toml_strings_read_back_unchanged() {
        for text in [r#"C:\a "b""#, "/srv/it's", "plain"] {
            let table: toml::Table = format!("x = {}", toml_string(text)).parse().unwrap();
            assert_eq!(table["x"].as_str(), Some(text));
        }
    }
}
