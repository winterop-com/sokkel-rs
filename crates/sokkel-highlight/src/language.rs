//! The table of languages. Each language tells the reader in `token.rs` what its comments, strings and words are.

/// How a string starts and ends.
pub(crate) struct Quote {
    pub start: &'static str,
    pub end: &'static str,
    /// A backslash in the string can be in front of the end.
    pub has_escapes: bool,
    pub has_lines: bool,
}

/// Where the keys of a data language are.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    None,
    /// `key: value`
    Colon,
    /// `key = value`, and `[section]`
    Equals,
    /// `"key": value`
    Strings,
}

/// A language or a format that the reader knows. Get one with
/// [`Language::find`], [`Language::named`] or [`Language::all`].
///
/// ```
/// use sokkel_highlight::Language;
///
/// let language = Language::named("ts");
/// assert_eq!(language.map(|language| language.name), Some("TypeScript"));
/// ```
pub struct Language {
    /// The name for a person, for example `TypeScript`.
    pub name: &'static str,
    pub(crate) extensions: &'static [&'static str],
    /// The names of files that have no extension, or an extension that does not tell the language.
    file_names: &'static [&'static str],
    /// The programs in the first line of a script, after `#!`.
    programs: &'static [&'static str],
    pub(crate) line_comments: &'static [&'static str],
    pub(crate) block_comment: Option<(&'static str, &'static str)>,
    pub(crate) has_nested_comments: bool,
    pub(crate) quotes: &'static [Quote],
    pub(crate) keywords: &'static [&'static str],
    pub(crate) constants: &'static [&'static str],
    pub(crate) ignores_case: bool,
    pub(crate) keys: Keys,
    /// A name with a capital letter is a type.
    pub(crate) has_types: bool,
    /// `'a` is a lifetime, `r#"a"#` is a string, `a!` is a macro and `#[a]` is an attribute.
    pub(crate) is_rust: bool,
    /// `/a/` is a regular expression.
    pub(crate) has_regex: bool,
    /// `$a` and `${a}` are variables.
    pub(crate) has_variables: bool,
    /// `#include` and the other lines for the preprocessor.
    pub(crate) has_preprocessor: bool,
}

const fn quote(mark: &'static str) -> Quote {
    Quote {
        start: mark,
        end: mark,
        has_escapes: true,
        has_lines: false,
    }
}

const fn raw(mark: &'static str) -> Quote {
    Quote {
        start: mark,
        end: mark,
        has_escapes: false,
        has_lines: false,
    }
}

const fn long(mark: &'static str) -> Quote {
    Quote {
        start: mark,
        end: mark,
        has_escapes: true,
        has_lines: true,
    }
}

const BASE: Language = Language {
    name: "",
    extensions: &[],
    file_names: &[],
    programs: &[],
    line_comments: &[],
    block_comment: None,
    has_nested_comments: false,
    quotes: &[quote("\""), quote("'")],
    keywords: &[],
    constants: &[],
    ignores_case: false,
    keys: Keys::None,
    has_types: false,
    is_rust: false,
    has_regex: false,
    has_variables: false,
    has_preprocessor: false,
};

/// The languages with comments as in C.
const C_BASE: Language = Language {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    has_types: true,
    constants: &["true", "false", "null"],
    ..BASE
};

macro_rules! words {
    ($($word:literal)*) => { &[$($word),*] };
}

pub(crate) static LANGUAGES: &[Language] = &[
    Language {
        name: "Rust",
        extensions: &["rs"],
        has_nested_comments: true,
        quotes: &[long("\"")],
        keywords: words!["as" "async" "await" "break" "const" "continue" "crate" "dyn" "else" "enum" "extern" "fn" "for"
            "if" "impl" "in" "let" "loop" "match" "mod" "move" "mut" "pub" "ref" "return" "self" "static" "struct"
            "super" "trait" "type" "unsafe" "use" "where" "while" "yield"],
        constants: &["true", "false"],
        is_rust: true,
        ..C_BASE
    },
    Language {
        name: "TypeScript",
        extensions: &["ts", "tsx", "mts", "cts"],
        programs: &["deno", "bun", "tsx", "ts-node"],
        quotes: &[quote("\""), quote("'"), long("`")],
        keywords: words!["abstract" "as" "async" "await" "break" "case" "catch" "class" "const" "continue" "declare"
            "default" "delete" "do" "else" "enum" "export" "extends" "finally" "for" "from" "function" "get" "if"
            "implements" "import" "in" "infer" "instanceof" "interface" "is" "keyof" "let" "namespace" "new" "of"
            "private" "protected" "public" "readonly" "return" "satisfies" "set" "static" "super" "switch" "this"
            "throw" "try" "type" "typeof" "var" "void" "while" "yield" "any" "boolean" "never" "number" "object"
            "string" "symbol" "unknown" "bigint"],
        constants: &["true", "false", "null", "undefined", "NaN", "Infinity"],
        has_regex: true,
        ..C_BASE
    },
    Language {
        name: "JavaScript",
        extensions: &["js", "mjs", "cjs", "jsx"],
        programs: &["node"],
        quotes: &[quote("\""), quote("'"), long("`")],
        keywords: words!["as" "async" "await" "break" "case" "catch" "class" "const" "continue" "debugger" "default"
            "delete" "do" "else" "export" "extends" "finally" "for" "from" "function" "get" "if" "import" "in"
            "instanceof" "let" "new" "of" "return" "set" "static" "super" "switch" "this" "throw" "try" "typeof" "var"
            "void" "while" "with" "yield"],
        constants: &["true", "false", "null", "undefined", "NaN", "Infinity"],
        has_regex: true,
        ..C_BASE
    },
    Language {
        name: "Python",
        extensions: &["py", "pyi", "pyw"],
        file_names: &["SConstruct", "Snakefile"],
        programs: &["python", "python3", "uv"],
        line_comments: &["#"],
        quotes: &[long("\"\"\""), long("'''"), quote("\""), quote("'")],
        keywords: words!["and" "as" "assert" "async" "await" "break" "case" "class" "continue" "def" "del" "elif" "else"
            "except" "finally" "for" "from" "global" "if" "import" "in" "is" "lambda" "match" "nonlocal" "not" "or"
            "pass" "raise" "return" "self" "try" "while" "with" "yield"],
        constants: &["True", "False", "None"],
        has_types: true,
        ..BASE
    },
    Language {
        name: "Go",
        extensions: &["go"],
        file_names: &["go.mod"],
        quotes: &[
            quote("\""),
            quote("'"),
            Quote {
                start: "`",
                end: "`",
                has_escapes: false,
                has_lines: true,
            },
        ],
        keywords: words!["break" "case" "chan" "const" "continue" "default" "defer" "else" "fallthrough" "for" "func"
            "go" "goto" "if" "import" "interface" "map" "package" "range" "return" "select" "struct" "switch" "type"
            "var" "any" "bool" "byte" "error" "float32" "float64" "int" "int8" "int16" "int32" "int64" "rune" "string"
            "uint" "uint8" "uint16" "uint32" "uint64" "uintptr" "module" "require" "replace"],
        constants: &["true", "false", "nil", "iota"],
        ..C_BASE
    },
    Language {
        name: "Swift",
        extensions: &["swift"],
        programs: &["swift"],
        has_nested_comments: true,
        quotes: &[long("\"\"\""), quote("\"")],
        keywords: words!["actor" "any" "as" "associatedtype" "async" "await" "break" "case" "catch" "class" "continue"
            "default" "defer" "deinit" "do" "else" "enum" "extension" "fileprivate" "final" "for" "func" "guard" "if"
            "import" "in" "init" "inout" "internal" "is" "lazy" "let" "mutating" "open" "operator" "override" "private"
            "protocol" "public" "repeat" "return" "self" "some" "static" "struct" "subscript" "super" "switch" "throw"
            "throws" "try" "typealias" "unowned" "var" "weak" "where" "while"],
        constants: &["true", "false", "nil"],
        ..C_BASE
    },
    Language {
        name: "Kotlin",
        extensions: &["kt", "kts"],
        has_nested_comments: true,
        quotes: &[long("\"\"\""), quote("\""), quote("'")],
        keywords: words!["abstract" "as" "break" "by" "catch" "class" "companion" "const" "continue" "data" "do" "else"
            "enum" "finally" "for" "fun" "if" "import" "in" "init" "inline" "interface" "internal" "is" "lateinit"
            "object" "open" "operator" "override" "package" "private" "protected" "public" "return" "sealed" "super"
            "suspend" "this" "throw" "try" "typealias" "val" "var" "when" "where" "while"],
        ..C_BASE
    },
    Language {
        name: "Java",
        extensions: &["java", "gradle", "groovy"],
        file_names: &["Jenkinsfile"],
        quotes: &[long("\"\"\""), quote("\""), quote("'")],
        keywords: words!["abstract" "assert" "boolean" "break" "byte" "case" "catch" "char" "class" "continue" "def"
            "default" "do" "double" "else" "enum" "extends" "final" "finally" "float" "for" "if" "implements" "import"
            "instanceof" "int" "interface" "long" "native" "new" "package" "permits" "private" "protected" "public"
            "record" "return" "sealed" "short" "static" "super" "switch" "synchronized" "this" "throw" "throws"
            "transient" "try" "var" "void" "volatile" "while" "yield"],
        ..C_BASE
    },
    Language {
        name: "C",
        extensions: &["c", "h", "cpp", "cc", "cxx", "hpp", "hh", "hxx", "m", "mm"],
        keywords: words!["alignas" "auto" "bool" "break" "case" "catch" "char" "class" "concept" "const" "constexpr"
            "continue" "decltype" "default" "delete" "do" "double" "else" "enum" "explicit" "extern" "final" "float"
            "for" "friend" "goto" "if" "inline" "int" "long" "mutable" "namespace" "new" "noexcept" "operator"
            "override" "private" "protected" "public" "register" "requires" "restrict" "return" "self" "short" "signed"
            "sizeof" "static" "struct" "super" "switch" "template" "this" "throw" "try" "typedef" "typename" "union"
            "unsigned" "using" "virtual" "void" "volatile" "while" "size_t" "int8_t" "int16_t" "int32_t" "int64_t"
            "uint8_t" "uint16_t" "uint32_t" "uint64_t"],
        constants: &["true", "false", "NULL", "nullptr", "nil", "YES", "NO"],
        has_preprocessor: true,
        ..C_BASE
    },
    Language {
        name: "C#",
        extensions: &["cs", "csx"],
        quotes: &[long("\"\"\""), quote("\""), quote("'")],
        keywords: words!["abstract" "as" "async" "await" "base" "bool" "break" "byte" "case" "catch" "char" "class"
            "const" "continue" "decimal" "default" "delegate" "do" "double" "else" "enum" "event" "explicit" "extern"
            "finally" "fixed" "float" "for" "foreach" "get" "goto" "if" "implicit" "in" "int" "interface" "internal"
            "is" "lock" "long" "namespace" "new" "object" "operator" "out" "override" "params" "private" "protected"
            "public" "readonly" "record" "ref" "return" "sealed" "set" "short" "sizeof" "static" "string" "struct"
            "switch" "this" "throw" "try" "typeof" "uint" "ulong" "unsafe" "using" "var" "virtual" "void" "when"
            "where" "while" "yield"],
        has_preprocessor: true,
        ..C_BASE
    },
    Language {
        name: "Dart",
        extensions: &["dart"],
        quotes: &[long("\"\"\""), long("'''"), quote("\""), quote("'")],
        keywords: words!["abstract" "as" "async" "await" "bool" "break" "case" "catch" "class" "const" "continue"
            "default" "do" "double" "dynamic" "else" "enum" "export" "extends" "extension" "factory" "final" "finally"
            "for" "get" "if" "implements" "import" "in" "int" "is" "late" "library" "mixin" "new" "num" "on" "operator"
            "part" "required" "rethrow" "return" "sealed" "set" "static" "super" "switch" "this" "throw" "try"
            "typedef" "var" "void" "while" "with" "yield"],
        ..C_BASE
    },
    Language {
        name: "Scala",
        extensions: &["scala", "sc"],
        has_nested_comments: true,
        quotes: &[long("\"\"\""), quote("\"")],
        keywords: words!["abstract" "case" "catch" "class" "def" "do" "else" "enum" "export" "extends" "extension"
            "final" "finally" "for" "given" "if" "implicit" "import" "lazy" "match" "new" "object" "override" "package"
            "private" "protected" "return" "sealed" "super" "then" "this" "throw" "trait" "try" "type" "using" "val"
            "var" "while" "with" "yield"],
        ..C_BASE
    },
    Language {
        name: "Zig",
        extensions: &["zig", "zon"],
        block_comment: None,
        keywords: words!["align" "and" "anytype" "asm" "break" "catch" "comptime" "const" "continue" "defer" "else"
            "enum" "errdefer" "error" "export" "extern" "fn" "for" "if" "inline" "noalias" "or" "orelse" "packed" "pub"
            "return" "struct" "switch" "test" "threadlocal" "try" "union" "unreachable" "usingnamespace" "var"
            "volatile" "while" "bool" "type" "void" "u8" "u16" "u32" "u64" "usize" "i8" "i16" "i32" "i64" "isize"
            "f32" "f64"],
        constants: &["true", "false", "null", "undefined"],
        ..C_BASE
    },
    Language {
        name: "PHP",
        extensions: &["php"],
        programs: &["php"],
        line_comments: &["//", "#"],
        quotes: &[long("\""), long("'")],
        keywords: words!["abstract" "array" "as" "break" "case" "catch" "class" "const" "continue" "declare" "default"
            "do" "echo" "else" "elseif" "enum" "extends" "final" "finally" "fn" "for" "foreach" "function" "global"
            "if" "implements" "include" "instanceof" "interface" "isset" "match" "namespace" "new" "print" "private"
            "protected" "public" "readonly" "require" "require_once" "return" "static" "switch" "throw" "trait" "try"
            "unset" "use" "var" "while" "yield" "bool" "float" "int" "string" "void"],
        has_variables: true,
        ..C_BASE
    },
    Language {
        name: "Ruby",
        extensions: &["rb", "rake", "gemspec"],
        file_names: &[
            "Gemfile",
            "Rakefile",
            "Brewfile",
            "Podfile",
            "Vagrantfile",
            "Fastfile",
        ],
        programs: &["ruby"],
        line_comments: &["#"],
        keywords: words!["alias" "and" "begin" "break" "case" "class" "def" "do" "else" "elsif" "end" "ensure" "for"
            "if" "in" "include" "module" "next" "not" "or" "private" "protected" "raise" "redo" "require"
            "require_relative" "rescue" "retry" "return" "self" "super" "then" "undef" "unless" "until" "when" "while"
            "yield"],
        constants: &["true", "false", "nil"],
        has_types: true,
        ..BASE
    },
    Language {
        name: "Lua",
        extensions: &["lua"],
        programs: &["lua", "luajit"],
        line_comments: &["--"],
        block_comment: Some(("--[[", "]]")),
        quotes: &[
            quote("\""),
            quote("'"),
            Quote {
                start: "[[",
                end: "]]",
                has_escapes: false,
                has_lines: true,
            },
        ],
        keywords: words!["and" "break" "do" "else" "elseif" "end" "for" "function" "goto" "if" "in" "local" "not" "or"
            "repeat" "return" "self" "then" "until" "while"],
        constants: &["true", "false", "nil"],
        ..BASE
    },
    Language {
        name: "SQL",
        extensions: &["sql"],
        line_comments: &["--"],
        block_comment: Some(("/*", "*/")),
        quotes: &[
            Quote {
                start: "'",
                end: "'",
                has_escapes: false,
                has_lines: true,
            },
            raw("\""),
            raw("`"),
        ],
        keywords: words!["add" "all" "alter" "and" "as" "asc" "begin" "between" "by" "cascade" "case" "check" "column"
            "commit" "conflict" "constraint" "create" "cross" "database" "default" "delete" "desc" "distinct" "do"
            "drop" "else" "end" "except" "exists" "foreign" "from" "full" "function" "grant" "group" "having" "if"
            "in" "index" "inner" "insert" "intersect" "into" "is" "join" "key" "left" "like" "limit" "materialized"
            "not" "nothing" "offset" "on" "or" "order" "outer" "over" "partition" "primary" "references" "returning"
            "returns" "right" "rollback" "schema" "select" "set" "table" "then" "to" "transaction" "trigger" "truncate"
            "union" "unique" "update" "using" "values" "view" "when" "where" "with" "bigint" "boolean" "bytea" "char"
            "date" "decimal" "double" "float" "int" "integer" "json" "jsonb" "numeric" "real" "serial" "smallint"
            "text" "time" "timestamp" "timestamptz" "uuid" "varchar"],
        constants: &["null", "true", "false"],
        ignores_case: true,
        ..BASE
    },
    Language {
        name: "Shell",
        extensions: &["sh", "bash", "zsh", "command", "ksh"],
        file_names: &[
            ".bashrc",
            ".bash_profile",
            ".zshrc",
            ".zprofile",
            ".zshenv",
            ".profile",
            ".envrc",
            "PKGBUILD",
        ],
        programs: &["sh", "bash", "zsh", "dash", "ksh"],
        line_comments: &["#"],
        quotes: &[
            long("\""),
            Quote {
                start: "'",
                end: "'",
                has_escapes: false,
                has_lines: true,
            },
        ],
        keywords: words!["alias" "break" "case" "continue" "declare" "do" "done" "elif" "else" "esac" "eval" "exec"
            "exit" "export" "fi" "for" "function" "if" "in" "local" "readonly" "return" "select" "set" "shift" "source"
            "then" "trap" "unset" "until" "while"],
        constants: &["true", "false"],
        has_variables: true,
        ..BASE
    },
    Language {
        name: "Dockerfile",
        extensions: &["dockerfile", "containerfile"],
        file_names: &["Dockerfile", "Containerfile"],
        line_comments: &["#"],
        keywords: words!["ADD" "ARG" "AS" "CMD" "COPY" "ENTRYPOINT" "ENV" "EXPOSE" "FROM" "HEALTHCHECK" "LABEL"
            "ONBUILD" "RUN" "SHELL" "STOPSIGNAL" "USER" "VOLUME" "WORKDIR"],
        has_variables: true,
        ..BASE
    },
    Language {
        name: "Makefile",
        extensions: &["mk", "mak"],
        file_names: &["Makefile", "GNUmakefile", "makefile"],
        programs: &["make"],
        line_comments: &["#"],
        keywords: words!["define" "else" "endef" "endif" "export" "ifdef" "ifeq" "ifndef" "ifneq" "include" "override"
            "unexport"],
        keys: Keys::Colon,
        has_variables: true,
        ..BASE
    },
    Language {
        name: "Just",
        extensions: &["just"],
        file_names: &["justfile", "Justfile", ".justfile"],
        line_comments: &["#"],
        keywords: words!["alias" "else" "export" "if" "import" "mod" "set"],
        constants: &["true", "false"],
        keys: Keys::Colon,
        ..BASE
    },
    Language {
        name: "JSON",
        extensions: &[
            "json", "geojson", "jsonl", "ndjson", "jsonc", "json5", "topojson", "ipynb",
        ],
        file_names: &[
            "bun.lock",
            "composer.lock",
            "flake.lock",
            "Pipfile.lock",
            "deno.lock",
            "Package.resolved",
        ],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        constants: &["true", "false", "null"],
        keys: Keys::Strings,
        ..BASE
    },
    Language {
        name: "YAML",
        extensions: &["yaml", "yml"],
        file_names: &[
            "yarn.lock",
            "Podfile.lock",
            "pubspec.lock",
            ".clang-format",
            "CITATION.cff",
        ],
        line_comments: &["#"],
        quotes: &[quote("\""), raw("'")],
        constants: &["true", "false", "null", "yes", "no", "on", "off"],
        keys: Keys::Colon,
        ..BASE
    },
    Language {
        name: "TOML",
        extensions: &["toml", "ini", "cfg", "env", "lock", "properties"],
        file_names: &[".env", ".gitconfig", ".editorconfig", ".npmrc", "config"],
        line_comments: &["#", ";"],
        quotes: &[
            long("\"\"\""),
            Quote {
                start: "'''",
                end: "'''",
                has_escapes: false,
                has_lines: true,
            },
            quote("\""),
            raw("'"),
        ],
        constants: &["true", "false", "inf", "nan"],
        keys: Keys::Equals,
        ..BASE
    },
    Language {
        name: "HCL",
        extensions: &["tf", "tfvars", "hcl"],
        line_comments: &["#", "//"],
        block_comment: Some(("/*", "*/")),
        quotes: &[quote("\"")],
        keywords: words!["data" "dynamic" "for" "for_each" "if" "in" "locals" "module" "moved" "output" "provider"
            "resource" "terraform" "variable"],
        constants: &["true", "false", "null"],
        keys: Keys::Equals,
        ..BASE
    },
    Language {
        name: "CSS",
        extensions: &["css"],
        block_comment: Some(("/*", "*/")),
        keys: Keys::Colon,
        ..BASE
    },
    Language {
        name: "SCSS",
        extensions: &["scss", "less"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        keys: Keys::Colon,
        has_variables: true,
        ..BASE
    },
    Language {
        name: "Protobuf",
        extensions: &["proto"],
        keywords: words!["enum" "extend" "import" "map" "message" "oneof" "option" "optional" "package" "public"
            "repeated" "required" "reserved" "returns" "rpc" "service" "stream" "syntax" "bool" "bytes" "double"
            "fixed32" "fixed64" "float" "int32" "int64" "sint32" "sint64" "string" "uint32" "uint64"],
        ..C_BASE
    },
];

/// Shows only the name, because the tables are long.
impl std::fmt::Debug for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Language").field(&self.name).finish()
    }
}

impl Language {
    /// Every language, for a list.
    ///
    /// ```
    /// use sokkel_highlight::Language;
    ///
    /// assert!(Language::all().iter().any(|language| language.name == "Rust"));
    /// ```
    pub fn all() -> &'static [Language] {
        LANGUAGES
    }

    /// Finds the language of a file by its name, without the folder. `text` is the text of the
    /// file, or its first line. It is necessary only for a script without an extension.
    ///
    /// ```
    /// use sokkel_highlight::Language;
    ///
    /// let name = |file, text| Language::find(file, text).map(|language| language.name);
    /// assert_eq!(name("main.rs", ""), Some("Rust"));
    /// assert_eq!(name("start", "#!/bin/bash\n"), Some("Shell"));
    /// assert_eq!(name("photo.jpg", ""), None);
    /// ```
    pub fn find(file_name: &str, text: &str) -> Option<&'static Language> {
        let find =
            |fits: &dyn Fn(&Language) -> bool| LANGUAGES.iter().find(|language| fits(language));
        let extension = file_name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_ascii_lowercase());
        // `Dockerfile.dev` and `.env.local` have the name first
        let first = file_name
            .get(1..)
            .and_then(|rest| rest.find('.'))
            .map_or(file_name, |at| &file_name[..=at]);

        find(&|language| language.file_names.contains(&file_name))
            .or_else(|| {
                find(&|language| {
                    extension
                        .as_deref()
                        .is_some_and(|name| language.extensions.contains(&name))
                })
            })
            .or_else(|| find(&|language| language.file_names.contains(&first)))
            .or_else(|| {
                program(text)
                    .and_then(|program| find(&|language| language.programs.contains(&program)))
            })
    }

    /// Finds a language by its name in a Markdown file or a notebook, for example `rust`, `py` or
    /// `bash`.
    ///
    /// ```
    /// use sokkel_highlight::Language;
    ///
    /// let name = |name| Language::named(name).map(|language| language.name);
    /// assert_eq!(name("bash"), Some("Shell"));
    /// assert_eq!(name("mermaid"), None);
    /// ```
    pub fn named(name: &str) -> Option<&'static Language> {
        let name = name.to_ascii_lowercase();
        let name = match name.as_str() {
            "golang" => "go",
            "c++" | "objective-c" | "objc" => "c",
            "csharp" => "cs",
            "ipython" | "ipython3" => "python",
            "console" | "shell-session" => "shell",
            "make" => "makefile",
            "docker" => "dockerfile",
            "terraform" => "hcl",
            name => name,
        };
        LANGUAGES.iter().find(|language| {
            language.name.eq_ignore_ascii_case(name)
                || language.extensions.contains(&name)
                || language.programs.contains(&name)
        })
    }
}

/// The program that runs a script: `python3` in `#!/usr/bin/env python3`.
fn program(text: &str) -> Option<&str> {
    let mut words = text.lines().next()?.strip_prefix("#!")?.split_whitespace();
    let program = words.next()?.rsplit('/').next()?;
    if program == "env" {
        words.find(|word| !word.starts_with('-'))
    } else {
        Some(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_the_language_of_its_name_or_its_first_line() {
        let name =
            |file: &str, text: &str| Language::find(file, text).map(|language| language.name);
        assert_eq!(name("main.rs", ""), Some("Rust"));
        assert_eq!(name("MAIN.RS", ""), Some("Rust"));
        assert_eq!(name("Dockerfile", ""), Some("Dockerfile"));
        assert_eq!(name("Dockerfile.dev", ""), Some("Dockerfile"));
        assert_eq!(name(".env.local", ""), Some("TOML"));
        assert_eq!(name("Cargo.lock", ""), Some("TOML"));
        assert_eq!(name("bun.lock", ""), Some("JSON"));
        assert_eq!(name("run", "#!/usr/bin/env -S uv run\n"), Some("Python"));
        assert_eq!(name("run", "#!/bin/bash\n"), Some("Shell"));
        assert_eq!(name("LICENSE", "The MIT License\n"), None);
        assert_eq!(name("", ""), None);
        assert_eq!(name("\u{e5}.\u{e5}", ""), None);
    }

    #[test]
    fn a_block_of_code_has_the_language_of_its_name() {
        let name = |name: &str| Language::named(name).map(|language| language.name);
        assert_eq!(name("Rust"), Some("Rust"));
        assert_eq!(name("ts"), Some("TypeScript"));
        assert_eq!(name("bash"), Some("Shell"));
        assert_eq!(name("c++"), Some("C"));
        assert_eq!(name("python3"), Some("Python"));
        assert_eq!(name(""), None);
        assert_eq!(name("mermaid"), None);
    }

    #[test]
    fn each_extension_and_name_has_one_language() {
        for list in [
            |language: &Language| language.extensions,
            |language: &Language| language.file_names,
        ] {
            let mut all: Vec<_> = LANGUAGES.iter().flat_map(list).collect();
            all.sort();
            let count = all.len();
            all.dedup();
            assert_eq!(all.len(), count);
        }
    }
}
