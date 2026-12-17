//! Extra tree-sitter grammars for the preview pane.
//!
//! The fork bundles a handful of grammars; this module registers the rest for
//! the filetypes a preview can show. It owns no state: the registry lives in
//! `opentui::syntax`, and [`register`] is the only write.
//!
//! ## Invariants
//!
//! - [`EXTRA_FILETYPES`] is emitted from the same `grammars!` list that
//!   [`register`] walks, so it cannot name a filetype that is not registered or
//!   miss one that is.
//! - Registration is lazy: a query compiles the first time a preview shows its
//!   language, never at boot.
//! - [`register`] is idempotent; registering again replaces the entry.

/// Declares the filetype-to-grammar table and everything derived from it.
macro_rules! grammars {
    ($($filetype:literal => $language:path, $query:path;)*) => {
        /// Every extra filetype this module registers.
        pub const EXTRA_FILETYPES: &[&str] = &[$($filetype),*];

        /// Registers the extra grammars for the preview pane, lazily.
        pub fn register() {
            // `.jsx` resolves to `javascriptreact`, but the fork registers only
            // `javascript`.
            opentui::syntax::register_alias("javascriptreact", "javascript");
            $(
                opentui::syntax::register_lazy($filetype, || {
                    opentui::syntax::Grammar::new($language, $query).compile().ok()
                });
            )*
        }
    };
}

grammars! {
    "json" => tree_sitter_json::LANGUAGE, tree_sitter_json::HIGHLIGHTS_QUERY;
    "toml" => tree_sitter_toml_ng::LANGUAGE, tree_sitter_toml_ng::HIGHLIGHTS_QUERY;
    "yaml" => tree_sitter_yaml::LANGUAGE, tree_sitter_yaml::HIGHLIGHTS_QUERY;
    "bash" => tree_sitter_bash::LANGUAGE, tree_sitter_bash::HIGHLIGHT_QUERY;
    "python" => tree_sitter_python::LANGUAGE, tree_sitter_python::HIGHLIGHTS_QUERY;
    "go" => tree_sitter_go::LANGUAGE, tree_sitter_go::HIGHLIGHTS_QUERY;
    "c" => tree_sitter_c::LANGUAGE, tree_sitter_c::HIGHLIGHT_QUERY;
    "cpp" => tree_sitter_cpp::LANGUAGE, tree_sitter_cpp::HIGHLIGHT_QUERY;
    "java" => tree_sitter_java::LANGUAGE, tree_sitter_java::HIGHLIGHTS_QUERY;
    "html" => tree_sitter_html::LANGUAGE, tree_sitter_html::HIGHLIGHTS_QUERY;
    "css" => tree_sitter_css::LANGUAGE, tree_sitter_css::HIGHLIGHTS_QUERY;
    "lua" => tree_sitter_lua::LANGUAGE, tree_sitter_lua::HIGHLIGHTS_QUERY;
    "xml" => tree_sitter_xml::LANGUAGE_XML, tree_sitter_xml::XML_HIGHLIGHT_QUERY;
    "ruby" => tree_sitter_ruby::LANGUAGE, tree_sitter_ruby::HIGHLIGHTS_QUERY;
    "php" => tree_sitter_php::LANGUAGE_PHP, tree_sitter_php::HIGHLIGHTS_QUERY;
    "ini" => tree_sitter_ini::LANGUAGE, tree_sitter_ini::HIGHLIGHTS_QUERY;
    "make" => tree_sitter_make::LANGUAGE, tree_sitter_make::HIGHLIGHTS_QUERY;
}

#[cfg(test)]
mod tests {
    use super::{EXTRA_FILETYPES, register};

    #[test]
    fn every_extra_filetype_registers_a_grammar_that_compiles() {
        register();
        for filetype in EXTRA_FILETYPES {
            assert!(opentui::syntax::prewarm(filetype), "{filetype} has no grammar that compiles");
        }
    }
}
