// Which language a file is, by its name and its first line, follows Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/shared/editor-language/editor-language-detect.ts
//   src/shared/editor-language/monaco-filename-language.ts
//   src/shared/editor-language/monaco-language-associations.json
//   src/shared/workspace-setup/setup-script-shebang.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The language of a file, named as Orca names it, and the syntax that colors it here.

/// Whole names that say the language, whatever their case.
#[rustfmt::skip]
const NAMES: &[(&str, &str)] = &[
    ("dockerfile", "dockerfile"), ("containerfile", "dockerfile"), ("jenkinsfile", "groovy"),
    ("makefile", "makefile"), ("gnumakefile", "makefile"), ("snakefile", "python"), ("justfile", "shell"),
    ("pkgbuild", "shell"), ("apkbuild", "shell"), (".justfile", "shell"), ("cmakelists.txt", "cmake"),
    ("fastfile", "ruby"), ("appfile", "ruby"), ("pubspec.lock", "yaml"), ("podfile.lock", "yaml"),
    ("cargo.lock", "ini"), ("poetry.lock", "ini"), ("uv.lock", "ini"), ("pipfile", "ini"),
    ("pipfile.lock", "json"), ("composer.lock", "json"), ("flake.lock", "json"), (".gitignore", "ini"),
    (".gitattributes", "ini"), (".editorconfig", "ini"), (".gitmodules", "ini"), (".env", "dotenv"),
    (".env.local", "dotenv"), (".env.development", "dotenv"), (".env.production", "dotenv"), (".envrc", "shell"),
    (".bashrc", "shell"), (".bash_profile", "shell"), (".bash_login", "shell"), (".bash_logout", "shell"),
    (".bash_aliases", "shell"), (".profile", "shell"), (".xprofile", "shell"), (".zshrc", "shell"),
    (".zshenv", "shell"), (".zprofile", "shell"), (".zlogin", "shell"), (".zlogout", "shell"),
];

/// The extensions of each language. The first list that has an extension wins.
#[rustfmt::skip]
const EXTENSIONS: &[(&str, &[&str])] = &[
    ("typescript", &["ts", "tsx", "cts", "mts"]), ("javascript", &["js", "jsx", "mjs", "cjs"]), ("json", &["json", "jsonc", "excalidraw"]),
    ("jsonl", &["jsonl", "ndjson"]), ("dotenv", &["env"]), ("notebook", &["ipynb"]), ("markdown", &["md", "mdx"]),
    ("quarto", &["qmd", "rmd", "rmarkdown"]), ("mermaid", &["mmd", "mermaid"]), ("css", &["css"]), ("scss", &["scss"]),
    ("less", &["less"]), ("html", &["html", "hml", "htm", "jsp", "jspf"]), ("liquid", &["liquid"]), ("twig", &["twig"]),
    ("xml", &["xml", "svg", "entitlements", "storyboard", "xib", "xcscheme"]), ("python", &["py", "pyi", "smk", "bazel", "bzl", "star"]),
    ("rust", &["rs"]), ("zig", &["zig"]), ("go", &["go"]), ("java", &["java"]), ("kotlin", &["kt", "kts"]), ("c", &["c", "h"]),
    ("cpp", &["cpp", "cc", "cxx", "hpp"]), ("cuda-cpp", &["cu", "cuh"]), ("csharp", &["cs"]), ("apex", &["cls", "trigger", "apex"]),
    ("ruby", &["rb", "podspec"]), ("php", &["php"]), ("swift", &["swift"]),
    ("shell", &["sh", "just", "bash", "zsh", "zsh-theme", "ksh", "ebuild", "eclass", "fish"]), ("bat", &["bat", "cmd"]), ("powershell", &["ps1"]),
    ("yaml", &["yaml", "yml"]), ("ini", &["toml", "ini", "cfg", "conf"]), ("sql", &["sql"]), ("graphql", &["graphql", "gql", "prisma"]),
    ("dockerfile", &["dockerfile", "containerfile"]), ("proto", &["proto"]), ("lua", &["lua"]), ("r", &["r"]),
    ("makefile", &["make", "mk"]), ("cmake", &["cmake"]), ("scala", &["scala"]),
    ("groovy", &["groovy", "gvy", "gy", "gsh", "gradle", "jenkinsfile"]), ("dart", &["dart"]), ("elixir", &["ex", "exs"]),
    ("erlang", &["erl", "hrl"]), ("haskell", &["hs"]), ("clojure", &["clj"]), ("sol", &["sol"]), ("vue", &["vue"]),
    ("svelte", &["svelte"]), ("astro", &["astro"]), ("glimmer-js", &["gjs"]), ("glimmer-ts", &["gts"]),
    ("systemverilog", &["sv", "svh"]), ("verilog", &["v", "vh"]), ("nim", &["nim", "nims", "nimble"]), ("lean", &["lean"]),
    ("typst", &["typ"]), ("hcl", &["tf", "hcl"]), ("abap", &["abap"]), ("csv", &["csv"]), ("tsv", &["tsv"]),
];

/// What Monaco registers by itself, after the lists above. A later one wins.
#[rustfmt::skip]
const MONACO_EXTENSIONS: &[(&str, &[&str])] = &[
    ("json", &[".bowerrc", ".jshintrc", ".jscsrc", ".eslintrc", ".babelrc", ".har"]), ("azcli", &[".azcli"]), ("bicep", &[".bicep"]),
    ("cameligo", &[".mligo"]), ("clojure", &[".cljs", ".cljc", ".edn"]), ("coffeescript", &[".coffee"]),
    ("cpp", &[".hh", ".hxx"]), ("csharp", &[".csx", ".cake"]), ("csp", &[".csp"]), ("cypher", &[".cypher", ".cyp"]),
    ("ecl", &[".ecl"]), ("flow9", &[".flow"]), ("fsharp", &[".fs", ".fsi", ".ml", ".mli", ".fsx", ".fsscript"]),
    ("freemarker2", &[".ftl", ".ftlh", ".ftlx"]), ("handlebars", &[".handlebars", ".hbs"]), ("hcl", &[".tfvars"]),
    ("html", &[".shtml", ".xhtml", ".mdoc", ".asp", ".aspx", ".jshtm"]), ("ini", &[".properties", ".gitconfig"]), ("java", &[".jav"]),
    ("javascript", &[".es6"]), ("julia", &[".jl"]), ("lexon", &[".lex"]), ("liquid", &[".html.liquid"]),
    ("m3", &[".m3", ".i3", ".mg", ".ig"]), ("markdown", &[".markdown", ".mdown", ".mkdn", ".mkd", ".mdwn", ".mdtxt", ".mdtext"]),
    ("mips", &[".s"]), ("msdax", &[".dax", ".msdax"]), ("objective-c", &[".m"]), ("pascal", &[".pas", ".p", ".pp"]),
    ("pascaligo", &[".ligo"]), ("perl", &[".pl", ".pm"]), ("php", &[".php4", ".php5", ".phtml", ".ctp"]), ("pla", &[".pla"]),
    ("postiats", &[".dats", ".sats", ".hats"]), ("powerquery", &[".pq", ".pqm"]), ("powershell", &[".psm1", ".psd1"]),
    ("pug", &[".jade", ".pug"]), ("python", &[".rpy", ".pyw", ".cpy", ".gyp", ".gypi"]), ("qsharp", &[".qs"]),
    ("r", &[".rhistory", ".rprofile", ".rt"]), ("razor", &[".cshtml", ".razor"]), ("redis", &[".redis"]),
    ("restructuredtext", &[".rst"]), ("ruby", &[".rbx", ".rjs", ".gemspec", ".pp", ".rake", ".ru", ".jbuilder", ".thor"]),
    ("rust", &[".rlib"]), ("sb", &[".sb"]), ("scala", &[".sc", ".sbt"]), ("scheme", &[".scm", ".ss", ".sch", ".rkt"]),
    ("sparql", &[".rq"]), ("st", &[".st", ".iecst", ".iecplc", ".lc3lib", ".tcpou", ".tcdut", ".tcgvl", ".tcio"]), ("aes", &[".aes"]),
    ("tcl", &[".tcl"]), ("typespec", &[".tsp"]), ("vb", &[".vb"]), ("wgsl", &[".wgsl"]),
    ("xml", &[".xsd", ".dtd", ".ascx", ".csproj", ".config", ".props", ".targets", ".wxi", ".wxl", ".wxs", ".xaml", ".svgz", ".opf", ".xslt", ".xsl"]),
];

/// Whole names that Monaco registers.
#[rustfmt::skip]
const MONACO_NAMES: &[(&str, &str)] = &[
    ("config", "ini"), (".gitconfig", "ini"), ("jakefile", "javascript"), ("rakefile", "ruby"),
    ("gemfile", "ruby"), ("guardfile", "ruby"), ("capfile", "ruby"), ("podfile", "ruby"),
    ("brewfile", "ruby"), ("vagrantfile", "ruby"),
];

const INTERPRETERS: &[(&str, &str)] = &[
    ("sh", "shell"),
    ("bash", "shell"),
    ("zsh", "shell"),
    ("dash", "shell"),
    ("ksh", "shell"),
    ("ash", "shell"),
    ("fish", "shell"),
    ("python", "python"),
    ("pypy", "python"),
    ("uv", "python"),
    ("node", "javascript"),
    ("nodejs", "javascript"),
    ("deno", "javascript"),
    ("bun", "javascript"),
    ("ts-node", "typescript"),
    ("tsx", "typescript"),
    ("ruby", "ruby"),
    ("perl", "perl"),
    ("rscript", "r"),
    ("php", "php"),
    ("lua", "lua"),
    ("luajit", "lua"),
    ("pwsh", "powershell"),
    ("powershell", "powershell"),
    ("groovy", "groovy"),
];

fn found<'a>(table: &'a [(&str, &str)], key: &str) -> Option<&'a str> {
    table
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, language)| *language)
}

/// The extension with the dot left off; a name that starts with its only dot is all extension.
fn extension(name: &str) -> &str {
    name.rfind('.').map_or("", |at| &name[at + 1..])
}

fn of_monaco(name: &str) -> Option<&'static str> {
    if let Some(language) = found(MONACO_NAMES, name) {
        return Some(language);
    }
    let mut best: Option<(usize, &str)> = None;
    for (language, endings) in MONACO_EXTENSIONS {
        for ending in endings.iter().filter(|ending| name.ends_with(*ending)) {
            if best.is_none_or(|(length, _)| ending.len() >= length) {
                best = Some((ending.len(), language));
            }
        }
    }
    best.map(|(_, language)| language)
}

/// The interpreter that the `#!` line of `text` names, without its version.
fn interpreter(text: &str) -> Option<String> {
    let line = text.lines().next()?.trim().strip_prefix("#!")?;
    let base = |token: &str| {
        let name = token.rsplit(['/', '\\']).next().unwrap_or_default();
        name.to_lowercase().trim_end_matches(".exe").to_owned()
    };
    let mut after_env = false;
    for token in line.split_whitespace() {
        let name = base(token);
        if name.is_empty() || name == "env" || name.starts_with('-') {
            after_env |= name == "env";
        } else if !(after_env && token.contains('=')) {
            return Some(
                name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
                    .to_owned(),
            );
        }
    }
    None
}

/// The language of the file called `name`, whose text starts with `text`.
pub(super) fn detect(name: &str, text: &str) -> &'static str {
    let lower = name.to_lowercase();
    let ending = extension(&lower);
    let listed = || {
        EXTENSIONS
            .iter()
            .find(|(_, endings)| endings.contains(&ending))
            .map(|(language, _)| *language)
    };
    let language = found(NAMES, &lower)
        .or_else(listed)
        .or_else(|| of_monaco(&lower))
        .or_else(|| lower.starts_with("jenkinsfile.").then_some("groovy"))
        .or_else(|| {
            let container = lower.starts_with("dockerfile.") || lower.starts_with("containerfile.");
            let ignored = matches!(ending, "dockerignore" | "containerignore");
            (container && !ignored).then_some("dockerfile")
        })
        .or_else(|| lower.starts_with(".env.").then_some("dotenv"));
    let by_first_line = || {
        // Only a name without an extension is told by its first line.
        ending.is_empty().then(|| interpreter(text)).flatten()
    };
    language
        .or_else(|| by_first_line().and_then(|name| found(INTERPRETERS, &name)))
        .unwrap_or("plaintext")
}

/// The name under which the highlighter knows the syntax of a file of `language`.
pub(super) fn grammar(language: &'static str, name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let ending = extension(&lower);
    let toml = ending == "toml" || ending == "lock" || lower == "pipfile";
    match language {
        "typescript" if ending == "tsx" => "tsx",
        "typescript" | "glimmer-ts" => "ts",
        "javascript" | "glimmer-js" => "js",
        "jsonl" | "notebook" => "json",
        "dotenv" => "env",
        "quarto" => "markdown",
        "shell" if ending == "fish" => "fish",
        "shell" => "bash",
        "csharp" => "cs",
        "cuda-cpp" => "cpp",
        "makefile" => "Makefile",
        "systemverilog" => "sv",
        "verilog" => "v",
        "hcl" => "tf",
        "handlebars" | "razor" => "html",
        "scheme" => "scm",
        "fsharp" if ending.starts_with("ml") => "ml",
        "ini" if toml => "toml",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{detect, grammar};

    #[test]
    fn a_file_is_of_the_language_that_orca_says() {
        for (name, language) in [
            ("main.rs", "rust"),
            ("App.TSX", "typescript"),
            ("Dockerfile", "dockerfile"),
            ("Dockerfile.dev", "dockerfile"),
            ("Dockerfile.dockerignore", "plaintext"),
            ("Jenkinsfile.release", "groovy"),
            ("Jenkinsfile.md", "markdown"),
            (".env", "dotenv"),
            (".env.staging", "dotenv"),
            (".bashrc", "shell"),
            ("Cargo.lock", "ini"),
            ("Gemfile", "ruby"),
            ("page.html.liquid", "liquid"),
            ("layout.pp", "ruby"),
            ("note.txt", "plaintext"),
        ] {
            assert_eq!(detect(name, ""), language, "{name}");
        }
        let by_line = |line| detect("run", line);
        assert_eq!(by_line("#!/usr/bin/env -S uv run --script\n"), "python");
        assert_eq!(by_line("#!/usr/bin/env LC_ALL=C bash\n"), "shell");
        assert_eq!(by_line("#!/usr/local/bin/python3.12\n"), "python");
        assert_eq!(by_line("plain words\n"), "plaintext");
        // A name with an extension is not told by its first line.
        assert_eq!(detect("run.txt", "#!/bin/sh\n"), "plaintext");
    }

    #[test]
    fn the_languages_have_a_syntax_that_colors_them() {
        let syntaxes = two_face::syntax::extra_newlines();
        let colored = "a.ts a.tsx a.js a.jsx a.json a.jsonl .env a.ipynb a.md a.mdx a.qmd a.css a.scss a.less \
            a.html a.twig a.xml a.svg a.py a.rs a.zig a.go a.java a.kt a.c a.cpp a.cu a.cs a.rb a.php a.swift \
            a.sh a.fish a.bat a.yaml a.toml a.ini Cargo.lock a.sql a.graphql Dockerfile a.proto a.lua a.r \
            Makefile CMakeLists.txt a.scala a.groovy a.dart a.ex a.erl a.hs a.clj a.sol a.vue a.svelte a.gjs \
            a.gts a.sv a.v a.nim a.lean a.tf a.csv a.tsv a.coffee a.ml a.hbs a.jl a.m a.pas a.pl a.rst a.scm \
            a.tcl a.wgsl a.cshtml";
        for name in colored.split_whitespace() {
            let grammar = grammar(detect(name, ""), name);
            assert!(
                syntaxes.find_syntax_by_token(grammar).is_some(),
                "{name}: {grammar}"
            );
        }
    }
}
