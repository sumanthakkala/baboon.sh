//! Syntax colours: a small tokenizer, one line at a time.
//!
//! It answers one question — which parts of this line are a comment, a string, a number, a
//! keyword, a type, a call — well enough to colour a file as an editor does, for the
//! languages a repository is usually made of. It is a lexer, not a parser: no grammar is
//! loaded, nothing is allocated per language, and a line costs a pass over its bytes.
//!
//! A line is read with the state the line before it ended in (inside a block comment, inside
//! a string that runs on), and gives back the state it ends in. That is all a caller keeps:
//! one small value per line start, and after an edit only the lines from the edit down to
//! the first one whose state did not change need reading again.

/// What a stretch of a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Comment,
    String,
    Number,
    Keyword,
    /// `true`, `nil`, `SOME_CONSTANT`, a shell's `$VARIABLE`.
    Constant,
    Type,
    /// A name being called.
    Function,
    /// A key of a mapping: JSON's `"name":`, YAML's `name:`, TOML's `name =`, CSS's `color:`.
    Key,
    /// A markup tag's name.
    Tag,
    /// A markup tag's attribute.
    Attribute,
    /// A Markdown heading.
    Heading,
}

/// A coloured stretch of a line, in bytes. What no span covers is plain text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

/// Where a line begins: in plain code, inside a block comment (how deep, where they nest),
/// or inside the string opened by one of the language's quotes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum State {
    #[default]
    Normal,
    Block(u8),
    Str(u8),
}

struct Quote {
    open: &'static str,
    close: &'static str,
    /// A backslash takes the next character with it.
    escapes: bool,
    /// The string runs on past the end of the line.
    multiline: bool,
    /// Only a character literal: `'a'`, `'\n'`. Anything else beginning this way is not a
    /// string (Rust's lifetimes).
    character: bool,
}

const fn quote(open: &'static str, close: &'static str, escapes: bool, multiline: bool) -> Quote {
    Quote { open, close, escapes, multiline, character: false }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Code,
    Markdown,
    Markup,
}

pub struct Language {
    pub name: &'static str,
    shape: Shape,
    line_comments: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    nests: bool,
    quotes: &'static [Quote],
    keywords: &'static [&'static str],
    constants: &'static [&'static str],
    types: &'static [&'static str],
    /// A name beginning with a capital is a type; one all in capitals a constant.
    capitals: bool,
    /// A name followed by `(` is a call.
    calls: bool,
    /// Characters a name may hold beside letters, digits and `_`.
    name_extra: &'static str,
    /// A name beginning with one of these is a constant (`$HOME`, `@attribute`).
    sigils: &'static str,
    /// A string followed by `:` is a key.
    string_keys: bool,
    /// A bare name at the start of a line followed by one of these is a key.
    key_ends: &'static str,
    /// Keywords are matched whatever their case.
    caseless: bool,
    /// A line comment begins only at the start of a word.
    comment_at_word: bool,
}

const BASE: Language = Language {
    name: "",
    shape: Shape::Code,
    line_comments: &[],
    block: None,
    nests: false,
    quotes: &[],
    keywords: &[],
    constants: &[],
    types: &[],
    capitals: false,
    calls: false,
    name_extra: "",
    sigils: "",
    string_keys: false,
    key_ends: "",
    caseless: false,
    comment_at_word: false,
};

const DOUBLE: Quote = quote("\"", "\"", true, false);
const SINGLE: Quote = quote("'", "'", true, false);
const C_QUOTES: &[Quote] = &[DOUBLE, SINGLE];
const SLASHES: &[&str] = &["//"];
const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

static RUST: Language = Language {
    name: "Rust",
    line_comments: SLASHES,
    block: C_BLOCK,
    nests: true,
    quotes: &[
        quote("r#\"", "\"#", false, true),
        quote("b\"", "\"", true, true),
        quote("\"", "\"", true, true),
        Quote { open: "'", close: "'", escapes: true, multiline: false, character: true },
    ],
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "fn", "for", "if", "impl", "in",
        "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "type",
        "unsafe", "use", "where", "while",
    ],
    constants: &["true", "false", "None", "Some", "Ok", "Err"],
    types: &["bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64"],
    capitals: true,
    calls: true,
    name_extra: "!",
    ..BASE
};

static SWIFT: Language = Language {
    name: "Swift",
    line_comments: SLASHES,
    block: C_BLOCK,
    nests: true,
    quotes: &[quote("\"\"\"", "\"\"\"", true, true), DOUBLE],
    keywords: &[
        "actor",
        "as",
        "associatedtype",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "continue",
        "default",
        "defer",
        "deinit",
        "do",
        "else",
        "enum",
        "extension",
        "fallthrough",
        "fileprivate",
        "final",
        "for",
        "func",
        "guard",
        "if",
        "import",
        "in",
        "indirect",
        "init",
        "inout",
        "internal",
        "is",
        "lazy",
        "let",
        "mutating",
        "nonisolated",
        "open",
        "operator",
        "override",
        "private",
        "protocol",
        "public",
        "repeat",
        "rethrows",
        "return",
        "self",
        "Self",
        "some",
        "any",
        "static",
        "struct",
        "subscript",
        "super",
        "switch",
        "throw",
        "throws",
        "try",
        "typealias",
        "var",
        "weak",
        "unowned",
        "where",
        "while",
    ],
    constants: &["true", "false", "nil"],
    capitals: true,
    calls: true,
    sigils: "@#",
    ..BASE
};

static SCRIPT: Language = Language {
    name: "JavaScript",
    line_comments: SLASHES,
    block: C_BLOCK,
    quotes: &[quote("`", "`", true, true), DOUBLE, SINGLE],
    keywords: &[
        "abstract",
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "get",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "is",
        "keyof",
        "let",
        "namespace",
        "new",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "satisfies",
        "set",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ],
    constants: &["true", "false", "null", "undefined", "NaN", "Infinity"],
    types: &["string", "number", "boolean", "any", "unknown", "never", "object", "symbol", "bigint"],
    capitals: true,
    calls: true,
    name_extra: "$",
    ..BASE
};

static PYTHON: Language = Language {
    name: "Python",
    line_comments: &["#"],
    quotes: &[quote("\"\"\"", "\"\"\"", true, true), quote("'''", "'''", true, true), DOUBLE, SINGLE],
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else", "except", "finally",
        "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "try",
        "while", "with", "yield", "self", "cls",
    ],
    constants: &["True", "False", "None"],
    types: &["int", "float", "str", "bool", "bytes", "list", "dict", "set", "tuple", "object"],
    capitals: true,
    calls: true,
    sigils: "@",
    ..BASE
};

static GO: Language = Language {
    name: "Go",
    line_comments: SLASHES,
    block: C_BLOCK,
    quotes: &[quote("`", "`", false, true), DOUBLE, SINGLE],
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ],
    constants: &["true", "false", "nil", "iota"],
    types: &[
        "bool", "byte", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64", "rune", "string", "uint", "uint8",
        "uint16", "uint32", "uint64", "uintptr", "any",
    ],
    calls: true,
    ..BASE
};

static C_LIKE: Language = Language {
    name: "C",
    line_comments: &["//", "#include", "#import", "#define", "#pragma", "#if", "#endif", "#else"],
    block: C_BLOCK,
    quotes: C_QUOTES,
    keywords: &[
        "auto",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "constexpr",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "explicit",
        "extern",
        "final",
        "for",
        "friend",
        "goto",
        "if",
        "inline",
        "namespace",
        "new",
        "noexcept",
        "operator",
        "override",
        "private",
        "protected",
        "public",
        "return",
        "sizeof",
        "static",
        "struct",
        "switch",
        "template",
        "this",
        "throw",
        "try",
        "typedef",
        "typename",
        "union",
        "using",
        "virtual",
        "volatile",
        "while",
    ],
    constants: &["true", "false", "NULL", "nullptr", "nil", "YES", "NO"],
    types: &[
        "bool", "char", "double", "float", "int", "long", "short", "signed", "unsigned", "void", "size_t", "uint8_t", "uint16_t",
        "uint32_t", "uint64_t", "int8_t", "int16_t", "int32_t", "int64_t", "id",
    ],
    capitals: true,
    calls: true,
    ..BASE
};

static JAVA: Language = Language {
    name: "Java",
    line_comments: SLASHES,
    block: C_BLOCK,
    quotes: &[quote("\"\"\"", "\"\"\"", true, true), DOUBLE, SINGLE],
    keywords: &[
        "abstract",
        "as",
        "assert",
        "break",
        "by",
        "case",
        "catch",
        "class",
        "companion",
        "const",
        "continue",
        "data",
        "default",
        "do",
        "else",
        "enum",
        "extends",
        "final",
        "finally",
        "for",
        "fun",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "internal",
        "is",
        "lateinit",
        "namespace",
        "native",
        "new",
        "object",
        "open",
        "out",
        "override",
        "package",
        "private",
        "protected",
        "public",
        "readonly",
        "record",
        "return",
        "sealed",
        "static",
        "super",
        "suspend",
        "switch",
        "synchronized",
        "this",
        "throw",
        "throws",
        "try",
        "using",
        "val",
        "var",
        "virtual",
        "void",
        "volatile",
        "when",
        "while",
    ],
    constants: &["true", "false", "null"],
    types: &["boolean", "byte", "char", "double", "float", "int", "long", "short", "string", "decimal", "object"],
    capitals: true,
    calls: true,
    sigils: "@",
    ..BASE
};

static RUBY: Language = Language {
    name: "Ruby",
    line_comments: &["#"],
    quotes: C_QUOTES,
    keywords: &[
        "alias", "and", "begin", "break", "case", "class", "def", "do", "else", "elsif", "end", "ensure", "for", "if", "in", "module",
        "next", "not", "or", "redo", "require", "rescue", "retry", "return", "self", "super", "then", "undef", "unless", "until", "when",
        "while", "yield",
    ],
    constants: &["true", "false", "nil"],
    capitals: true,
    calls: true,
    name_extra: "?",
    sigils: "@:",
    comment_at_word: true,
    ..BASE
};

static SHELL: Language = Language {
    name: "Shell",
    line_comments: &["#"],
    quotes: &[quote("\"", "\"", true, true), quote("'", "'", false, true)],
    keywords: &[
        "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in", "local", "readonly", "return",
        "select", "set", "source", "then", "typeset", "unset", "until", "while", "echo", "exit", "cd",
    ],
    constants: &["true", "false"],
    sigils: "$",
    name_extra: "-",
    comment_at_word: true,
    ..BASE
};

static JSON: Language = Language {
    name: "JSON",
    line_comments: SLASHES,
    block: C_BLOCK,
    quotes: &[DOUBLE],
    constants: &["true", "false", "null"],
    string_keys: true,
    ..BASE
};

static YAML: Language = Language {
    name: "YAML",
    line_comments: &["#"],
    quotes: C_QUOTES,
    constants: &["true", "false", "null", "yes", "no", "on", "off"],
    name_extra: "-./",
    key_ends: ":",
    comment_at_word: true,
    ..BASE
};

static TOML: Language = Language {
    name: "TOML",
    line_comments: &["#", ";"],
    quotes: &[quote("\"\"\"", "\"\"\"", true, true), quote("'''", "'''", false, true), DOUBLE, quote("'", "'", false, false)],
    constants: &["true", "false"],
    name_extra: "-.",
    key_ends: "=",
    ..BASE
};

static MAKE: Language = Language {
    name: "Makefile",
    line_comments: &["#"],
    quotes: C_QUOTES,
    keywords: &["ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", "include", "export", "define", "endef"],
    sigils: "$",
    name_extra: "-.",
    key_ends: ":=",
    comment_at_word: true,
    ..BASE
};

static DOCKER: Language = Language {
    name: "Dockerfile",
    line_comments: &["#"],
    quotes: C_QUOTES,
    keywords: &[
        "FROM",
        "RUN",
        "CMD",
        "LABEL",
        "EXPOSE",
        "ENV",
        "ADD",
        "COPY",
        "ENTRYPOINT",
        "VOLUME",
        "USER",
        "WORKDIR",
        "ARG",
        "ONBUILD",
        "AS",
        "HEALTHCHECK",
        "SHELL",
    ],
    sigils: "$",
    ..BASE
};

static CSS: Language = Language {
    name: "CSS",
    line_comments: SLASHES,
    block: C_BLOCK,
    quotes: C_QUOTES,
    keywords: &["import", "media", "supports", "keyframes", "font-face", "include", "mixin", "use", "extend", "important"],
    name_extra: "-",
    sigils: "$@",
    key_ends: ":",
    calls: true,
    ..BASE
};

static SQL: Language = Language {
    name: "SQL",
    line_comments: &["--"],
    block: C_BLOCK,
    quotes: &[quote("'", "'", false, true), DOUBLE],
    keywords: &[
        "add",
        "all",
        "alter",
        "and",
        "as",
        "asc",
        "begin",
        "between",
        "by",
        "cascade",
        "case",
        "check",
        "column",
        "commit",
        "constraint",
        "create",
        "cross",
        "database",
        "default",
        "delete",
        "desc",
        "distinct",
        "drop",
        "else",
        "end",
        "exists",
        "foreign",
        "from",
        "full",
        "group",
        "having",
        "if",
        "in",
        "index",
        "inner",
        "insert",
        "into",
        "is",
        "join",
        "key",
        "left",
        "like",
        "limit",
        "not",
        "on",
        "or",
        "order",
        "outer",
        "primary",
        "references",
        "returning",
        "right",
        "rollback",
        "select",
        "set",
        "table",
        "then",
        "union",
        "unique",
        "update",
        "using",
        "values",
        "view",
        "when",
        "where",
        "with",
    ],
    constants: &["true", "false", "null"],
    types: &[
        "bigint",
        "boolean",
        "bytea",
        "char",
        "date",
        "decimal",
        "integer",
        "int",
        "json",
        "jsonb",
        "numeric",
        "serial",
        "smallint",
        "text",
        "time",
        "timestamp",
        "timestamptz",
        "uuid",
        "varchar",
    ],
    calls: true,
    caseless: true,
    ..BASE
};

static MARKDOWN: Language = Language { name: "Markdown", shape: Shape::Markdown, ..BASE };

static MARKUP: Language =
    Language { name: "HTML", shape: Shape::Markup, block: Some(("<!--", "-->")), quotes: C_QUOTES, name_extra: "-:.", ..BASE };

impl Language {
    /// The language a file is written in, by its name; `None` for one drawn as plain text.
    pub fn of(file_name: &str) -> Option<&'static Language> {
        let name = file_name.rsplit('/').next().unwrap_or(file_name);
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "makefile" | "gnumakefile" => return Some(&MAKE),
            "dockerfile" | "containerfile" => return Some(&DOCKER),
            "gemfile" | "rakefile" | "podfile" => return Some(&RUBY),
            ".zshrc" | ".bashrc" | ".profile" | ".zprofile" | ".bash_profile" | ".envrc" => return Some(&SHELL),
            ".gitconfig" | ".editorconfig" | "cargo.lock" => return Some(&TOML),
            _ => {}
        }
        if lower.starts_with("dockerfile.") {
            return Some(&DOCKER);
        }
        if lower.starts_with(".env") {
            return Some(&TOML);
        }
        Some(match lower.rsplit_once('.')?.1 {
            "rs" => &RUST,
            "swift" => &SWIFT,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => &SCRIPT,
            "py" | "pyi" => &PYTHON,
            "go" => &GO,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" | "metal" | "glsl" => &C_LIKE,
            "java" | "kt" | "kts" | "cs" | "scala" | "groovy" | "gradle" | "dart" => &JAVA,
            "rb" | "rake" | "gemspec" => &RUBY,
            "sh" | "bash" | "zsh" | "fish" | "command" => &SHELL,
            "json" | "jsonc" | "json5" | "jsonl" | "webmanifest" => &JSON,
            "yaml" | "yml" => &YAML,
            "toml" | "ini" | "cfg" | "conf" | "properties" => &TOML,
            "mk" => &MAKE,
            "css" | "scss" | "less" => &CSS,
            "sql" => &SQL,
            "md" | "markdown" | "mdx" => &MARKDOWN,
            "html" | "htm" | "xml" | "svg" | "plist" | "xib" | "storyboard" | "vue" | "svelte" | "entitlements" => &MARKUP,
            _ => return None,
        })
    }

    fn is_name(&self, ch: char) -> bool {
        ch.is_alphanumeric() || ch == '_' || self.name_extra.contains(ch)
    }

    fn starts_name(&self, ch: char) -> bool {
        ch.is_alphabetic() || ch == '_' || self.sigils.contains(ch)
    }

    fn listed(&self, list: &[&str], word: &str) -> bool {
        if self.caseless {
            list.iter().any(|entry| entry.eq_ignore_ascii_case(word))
        } else {
            list.contains(&word)
        }
    }

    /// Reads one line, beginning in the state the line before ended in. Gives the coloured
    /// stretches, in order and never overlapping, and the state the next line begins in.
    pub fn line(&self, text: &str, state: State) -> (Vec<Span>, State) {
        match self.shape {
            Shape::Code => self.code(text, state),
            Shape::Markdown => markdown(text, state),
            Shape::Markup => self.markup(text, state),
        }
    }

    /// The end of a block comment begun before `from`, and how deep it leaves things.
    fn block_end(&self, text: &str, from: usize, mut depth: u8) -> (usize, u8) {
        let Some((open, close)) = self.block else { return (text.len(), 0) };
        let mut at = from;
        while at < text.len() {
            let rest = &text[at..];
            if rest.starts_with(close) {
                at += close.len();
                depth -= 1;
                if depth == 0 {
                    return (at, 0);
                }
            } else if self.nests && rest.starts_with(open) {
                at += open.len();
                depth = depth.saturating_add(1);
            } else {
                at += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
        (text.len(), depth)
    }

    /// The end of a string begun before `from`: where it closes, or `None` when the line ends first.
    fn string_end(&self, quote: &Quote, text: &str, from: usize) -> Option<usize> {
        let mut at = from;
        while at < text.len() {
            let rest = &text[at..];
            if quote.escapes && rest.starts_with('\\') {
                at += 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
            } else if rest.starts_with(quote.close) {
                return Some(at + quote.close.len());
            } else {
                at += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
        None
    }

    fn code(&self, text: &str, state: State) -> (Vec<Span>, State) {
        let mut spans: Vec<Span> = Vec::new();
        let mut at = 0;
        // What the line began inside runs on first.
        match state {
            State::Block(depth) => {
                let (end, left) = self.block_end(text, 0, depth.max(1));
                if end > 0 {
                    spans.push(Span { start: 0, end, kind: Kind::Comment });
                }
                if left > 0 {
                    return (spans, State::Block(left));
                }
                at = end;
            }
            State::Str(index) => {
                let Some(quote) = self.quotes.get(index as usize) else { return (spans, State::Normal) };
                match self.string_end(quote, text, 0) {
                    Some(end) => {
                        spans.push(Span { start: 0, end, kind: Kind::String });
                        at = end;
                    }
                    None => {
                        if !text.is_empty() {
                            spans.push(Span { start: 0, end: text.len(), kind: Kind::String });
                        }
                        return (spans, State::Str(index));
                    }
                }
            }
            State::Normal => {}
        }
        // Only blanks (and a list's dash) so far: a bare name here can be a key.
        let mut leading = true;
        // The word before was the one that declares a function: the next name is its name,
        // whatever follows it (`fn at<'a>(`).
        let mut declares = false;
        while at < text.len() {
            let rest = &text[at..];
            let ch = rest.chars().next().unwrap_or(' ');
            if ch.is_whitespace() {
                at += ch.len_utf8();
                continue;
            }
            let word_start = at == 0 || text[..at].ends_with(char::is_whitespace);
            if (!self.comment_at_word || word_start) && self.line_comments.iter().any(|prefix| rest.starts_with(prefix)) {
                spans.push(Span { start: at, end: text.len(), kind: Kind::Comment });
                return (spans, State::Normal);
            }
            if let Some((open, _)) = self.block.filter(|(open, _)| rest.starts_with(open)) {
                let (end, left) = self.block_end(text, at + open.len(), 1);
                spans.push(Span { start: at, end, kind: Kind::Comment });
                if left > 0 {
                    return (spans, State::Block(left));
                }
                at = end;
                leading = false;
                continue;
            }
            if let Some((index, quote)) = self.quotes.iter().enumerate().find(|(_, quote)| rest.starts_with(quote.open)) {
                let body = at + quote.open.len();
                let end = self.string_end(quote, text, body);
                // A character literal is one character or one escape between its quotes, or
                // it was never one.
                let literal = !quote.character || {
                    let inside = &text[body..];
                    let one = inside.chars().next().map_or(0, char::len_utf8);
                    if inside.starts_with('\\') {
                        end.is_some_and(|end| end - body <= 12)
                    } else {
                        one > 0 && inside[one..].starts_with(quote.close)
                    }
                };
                if literal {
                    match end {
                        Some(end) => {
                            let after = text[end..].trim_start();
                            let kind = if self.string_keys && after.starts_with(':') { Kind::Key } else { Kind::String };
                            spans.push(Span { start: at, end, kind });
                            at = end;
                        }
                        None => {
                            spans.push(Span { start: at, end: text.len(), kind: Kind::String });
                            return (spans, if quote.multiline { State::Str(index as u8) } else { State::Normal });
                        }
                    }
                    leading = false;
                    continue;
                }
            }
            if ch.is_ascii_digit() {
                let end = at + rest.find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '_')).unwrap_or(rest.len());
                // `1..10` is two numbers and a range, not one number.
                let end = text[at..end].find("..").map_or(end, |dots| at + dots);
                spans.push(Span { start: at, end, kind: Kind::Number });
                at = end;
                leading = false;
                continue;
            }
            if self.starts_name(ch) {
                let end =
                    at + ch.len_utf8() + rest[ch.len_utf8()..].find(|ch: char| !self.is_name(ch)).unwrap_or(rest.len() - ch.len_utf8());
                let word = &text[at..end];
                let after = text[end..].trim_start();
                let named = std::mem::replace(&mut declares, self.calls && matches!(word, "fn" | "func" | "def" | "function" | "fun"));
                let kind = if leading && !self.key_ends.is_empty() && after.starts_with(|ch: char| self.key_ends.contains(ch)) {
                    Some(Kind::Key)
                } else if named && !self.listed(self.keywords, word) {
                    Some(Kind::Function)
                } else if self.listed(self.keywords, word) {
                    Some(Kind::Keyword)
                } else if self.listed(self.constants, word) || self.sigils.contains(ch) {
                    Some(Kind::Constant)
                } else if self.listed(self.types, word) {
                    Some(Kind::Type)
                } else if self.calls && after.starts_with('(') {
                    Some(Kind::Function)
                } else if self.capitals && ch.is_uppercase() {
                    let shouting = word.len() > 1 && !word.chars().any(char::is_lowercase);
                    Some(if shouting { Kind::Constant } else { Kind::Type })
                } else {
                    None
                };
                if let Some(kind) = kind {
                    spans.push(Span { start: at, end, kind });
                }
                at = end;
                leading = false;
                continue;
            }
            // A list's dash keeps a YAML key a key; anything else ends the line's lead.
            if ch != '-' {
                leading = false;
            }
            at += ch.len_utf8();
        }
        (spans, State::Normal)
    }

    fn markup(&self, text: &str, state: State) -> (Vec<Span>, State) {
        let mut spans = Vec::new();
        let mut at = 0;
        if let State::Block(depth) = state {
            let (end, left) = self.block_end(text, 0, depth.max(1));
            if end > 0 {
                spans.push(Span { start: 0, end, kind: Kind::Comment });
            }
            if left > 0 {
                return (spans, State::Block(left));
            }
            at = end;
        }
        let mut in_tag = false;
        let mut named = false;
        while at < text.len() {
            let rest = &text[at..];
            let ch = rest.chars().next().unwrap_or(' ');
            if rest.starts_with("<!--") {
                let (end, left) = self.block_end(text, at + 4, 1);
                spans.push(Span { start: at, end, kind: Kind::Comment });
                if left > 0 {
                    return (spans, State::Block(left));
                }
                at = end;
            } else if ch == '<' {
                in_tag = true;
                named = false;
                at += 1;
            } else if ch == '>' {
                in_tag = false;
                at += 1;
            } else if in_tag && (ch == '"' || ch == '\'') {
                let quote = if ch == '"' { &DOUBLE } else { &SINGLE };
                let end = self.string_end(quote, text, at + 1).unwrap_or(text.len());
                spans.push(Span { start: at, end, kind: Kind::String });
                at = end;
            } else if in_tag && (ch.is_alphabetic() || ch == '_') {
                let end = at + rest.find(|ch: char| !self.is_name(ch)).unwrap_or(rest.len());
                spans.push(Span { start: at, end, kind: if named { Kind::Attribute } else { Kind::Tag } });
                named = true;
                at = end;
            } else {
                at += ch.len_utf8();
            }
        }
        (spans, State::Normal)
    }
}

/// Markdown as source: headings, fenced code, inline code. A fence holds the lines inside it.
fn markdown(text: &str, state: State) -> (Vec<Span>, State) {
    let whole = |kind| if text.is_empty() { Vec::new() } else { vec![Span { start: 0, end: text.len(), kind }] };
    let trimmed = text.trim_start();
    let fence = trimmed.starts_with("```") || trimmed.starts_with("~~~");
    if state != State::Normal {
        return (whole(Kind::String), if fence { State::Normal } else { state });
    }
    if fence {
        return (whole(Kind::String), State::Block(1));
    }
    if trimmed.starts_with('#') && trimmed.trim_start_matches('#').starts_with(' ') {
        return (whole(Kind::Heading), State::Normal);
    }
    let mut spans = Vec::new();
    if trimmed.starts_with("> ") {
        return (whole(Kind::Comment), State::Normal);
    }
    let mut at = 0;
    while let Some(open) = text[at..].find('`') {
        let start = at + open;
        match text[start + 1..].find('`') {
            Some(close) => {
                let end = start + 1 + close + 1;
                spans.push(Span { start, end, kind: Kind::String });
                at = end;
            }
            None => break,
        }
    }
    (spans, State::Normal)
}

/// The state each line of a text begins in, and one more: the state after its last line.
pub fn states(language: &Language, lines: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<State> {
    let mut out = vec![State::Normal];
    let mut state = State::Normal;
    for line in lines {
        state = language.line(line.as_ref(), state).1;
        out.push(state);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line's coloured stretches as their text and kind.
    fn read<'a>(language: &Language, text: &'a str, state: State) -> (Vec<(&'a str, Kind)>, State) {
        let (spans, state) = language.line(text, state);
        // In order, never overlapping, on character boundaries.
        let mut last = 0;
        for span in &spans {
            assert!(span.start >= last && span.end > span.start && span.end <= text.len(), "{span:?} in {text:?}");
            assert!(text.is_char_boundary(span.start) && text.is_char_boundary(span.end));
            last = span.end;
        }
        (spans.iter().map(|span| (&text[span.start..span.end], span.kind)).collect(), state)
    }

    fn plain<'a>(language: &Language, text: &'a str) -> Vec<(&'a str, Kind)> {
        read(language, text, State::Normal).0
    }

    #[test]
    fn a_file_name_says_its_language() {
        let named = |name: &str| Language::of(name).map(|language| language.name);
        assert_eq!(named("src/main.rs"), Some("Rust"));
        assert_eq!(named("App.swift"), Some("Swift"));
        assert_eq!(named("index.tsx"), Some("JavaScript"));
        assert_eq!(named("Makefile"), Some("Makefile"));
        assert_eq!(named("Dockerfile.dev"), Some("Dockerfile"));
        assert_eq!(named(".env.local"), Some("TOML"));
        assert_eq!(named("package.json"), Some("JSON"));
        assert_eq!(named("README.md"), Some("Markdown"));
        assert_eq!(named("Info.plist"), Some("HTML"));
        assert_eq!(named("notes.txt"), None);
        assert_eq!(named("LICENSE"), None);
    }

    #[test]
    fn rust_keywords_types_calls_strings_numbers_and_comments() {
        use Kind::*;
        assert_eq!(
            plain(&RUST, "pub fn total(items: &[Item]) -> u64 { items.len() as u64 + 0x1F } // sum"),
            [
                ("pub", Keyword),
                ("fn", Keyword),
                ("total", Function),
                ("Item", Type),
                ("u64", Type),
                ("len", Function),
                ("as", Keyword),
                ("u64", Type),
                ("0x1F", Number),
                ("// sum", Comment)
            ]
        );
        // A lifetime is not the start of a character; a character is a string.
        assert_eq!(plain(&RUST, "fn at<'a>(x: &'a str) -> char { 'x' }")[..2], [("fn", Keyword), ("at", Function)]);
        assert!(plain(&RUST, "fn at<'a>(x: &'a str) -> char { 'x' }").contains(&("'x'", String)));
        assert!(!plain(&RUST, "fn at<'a>(x: &'a str) {}").iter().any(|(_, kind)| *kind == String));
        assert_eq!(plain(&RUST, r#"let s = "a \" b"; MAX"#), [("let", Keyword), (r#""a \" b""#, String), ("MAX", Constant)]);
        assert_eq!(plain(&RUST, "for i in 1..10 {}"), [("for", Keyword), ("in", Keyword), ("1", Number), ("10", Number)]);
        assert_eq!(plain(&RUST, "println!(\"hi\")"), [("println!", Function), ("\"hi\"", String)]);
    }

    #[test]
    fn a_block_comment_and_a_string_run_on_across_lines() {
        use Kind::*;
        let (first, state) = read(&RUST, "let a = 1; /* begins /* and nests", State::Normal);
        assert_eq!(first.last(), Some(&("/* begins /* and nests", Comment)));
        assert_eq!(state, State::Block(2));
        let (second, state) = read(&RUST, "still */ inside", state);
        assert_eq!((second, state), (vec![("still */ inside", Comment)], State::Block(1)));
        let (third, state) = read(&RUST, "done */ let b = 2;", state);
        assert_eq!((third, state), (vec![("done */", Comment), ("let", Keyword), ("2", Number)], State::Normal));
        // C's comments do not nest.
        let (_, state) = read(&C_LIKE, "/* a /* b", State::Normal);
        assert_eq!(read(&C_LIKE, "c */ int x;", state), (vec![("c */", Comment), ("int", Type)], State::Normal));

        // Python's triple quotes; a plain quote left open ends with its line.
        let (_, state) = read(&PYTHON, "text = \"\"\"first", State::Normal);
        assert_eq!(state, State::Str(0));
        assert_eq!(read(&PYTHON, "middle", state), (vec![("middle", String)], State::Str(0)));
        assert_eq!(read(&PYTHON, "last\"\"\" + x", state), (vec![("last\"\"\"", String)], State::Normal));
        assert_eq!(read(&PYTHON, "name = 'unclosed", State::Normal).1, State::Normal);
        // The states of a whole text: one per line start, and the one after the last line.
        assert_eq!(
            states(&RUST, ["/*", "x", "*/", "fn a() {}"]),
            [State::Normal, State::Block(1), State::Block(1), State::Normal, State::Normal]
        );
    }

    #[test]
    fn keys_in_json_yaml_and_toml_and_shell_variables() {
        use Kind::*;
        assert_eq!(
            plain(&JSON, r#"  "name": "baboon", "private": true, "size": 12"#),
            [("\"name\"", Key), ("\"baboon\"", String), ("\"private\"", Key), ("true", Constant), ("\"size\"", Key), ("12", Number)]
        );
        assert_eq!(plain(&YAML, "  - name: build # the job"), [("name", Key), ("# the job", Comment)]);
        assert_eq!(plain(&YAML, "url: http://example.com/#anchor"), [("url", Key)], "a # inside a word is not a comment");
        assert_eq!(plain(&TOML, "max_width = 140"), [("max_width", Key), ("140", Number)]);
        assert_eq!(
            plain(&SHELL, "if [ -n \"$HOME\" ]; then echo $PATH; fi # done"),
            [
                ("if", Keyword),
                ("\"$HOME\"", String),
                ("then", Keyword),
                ("echo", Keyword),
                ("$PATH", Constant),
                ("fi", Keyword),
                ("# done", Comment)
            ]
        );
        assert_eq!(plain(&SQL, "SELECT id FROM pods -- all"), [("SELECT", Keyword), ("FROM", Keyword), ("-- all", Comment)]);
    }

    #[test]
    fn markdown_headings_fences_and_markup_tags() {
        use Kind::*;
        assert_eq!(plain(&MARKDOWN, "## Building"), [("## Building", Heading)]);
        assert_eq!(plain(&MARKDOWN, "Run `make build` then `make test`."), [("`make build`", String), ("`make test`", String)]);
        assert_eq!(plain(&MARKDOWN, "#hashtag is not a heading"), []);
        let (_, state) = read(&MARKDOWN, "```sh", State::Normal);
        assert_eq!(read(&MARKDOWN, "# not a heading in here", state), (vec![("# not a heading in here", String)], state));
        assert_eq!(read(&MARKDOWN, "```", state).1, State::Normal);

        assert_eq!(
            plain(&MARKUP, r#"<a href="x" class='y'>text</a> <!-- note -->"#),
            [
                ("a", Tag),
                ("href", Attribute),
                ("\"x\"", String),
                ("class", Attribute),
                ("'y'", String),
                ("a", Tag),
                ("<!-- note -->", Comment)
            ]
        );
        let (_, state) = read(&MARKUP, "<!-- begins", State::Normal);
        assert_eq!(read(&MARKUP, "ends --> <br>", state), (vec![("ends -->", Comment), ("br", Tag)], State::Normal));
    }

    #[test]
    fn text_that_is_not_ascii_is_read_whole() {
        use Kind::*;
        assert_eq!(
            plain(&SWIFT, "let título = \"café ☕\" // añadir"),
            [("let", Keyword), ("\"café ☕\"", String), ("// añadir", Comment)]
        );
        assert_eq!(plain(&RUST, "/* ☃ */ x"), [("/* ☃ */", Comment)]);
        // Nothing to colour, nothing lost.
        assert_eq!(plain(&RUST, ""), []);
        assert_eq!(read(&RUST, "", State::Block(1)).1, State::Block(1));
    }
}
