//! Text and Markdown rendering helpers for the preview body.
//!
//! These build the fork widgets from preview content: the wrapped Markdown
//! source with one code renderer per fence language, the wrap mapping, the
//! actual header row count, and the muted details line under the header. They
//! hold no state.

use opentui::prelude::App;
use std::path::Path;

pub(super) fn markdown_with_wrap(
    app: &App,
    text: &str,
    wrap: crate::browser::geometry::WrapMode,
) -> opentui::widget::Markdown {
    use opentui::prelude::Widget;
    let native = preview_wrap(wrap);
    let mut markdown =
        opentui::widget::Markdown::new(app).prose_wrap(native).table_options(opentui::widget::MarkdownTableOptions {
            wrap: Some(native),
            ..opentui::widget::MarkdownTableOptions::default()
        });
    for language in fence_languages(text) {
        markdown = markdown.code_block_renderer(&language, move |block| {
            let code = opentui::widget::Code::new(block.app)
                .set_code(block.code)
                .filetype(block.language)
                .wrap(native)
                .focusable(false);
            let code = if block.closed { code.finish() } else { code };
            Some(code.as_any())
        });
    }
    markdown.set_markdown(text.to_owned())
}

/// The distinct fence languages of one Markdown source, as filetypes.
pub(super) fn fence_languages(text: &str) -> Vec<String> {
    let mut languages: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("```").or_else(|| trimmed.strip_prefix("~~~")) else {
            continue;
        };
        let Some(info) = rest.split_whitespace().next() else {
            continue;
        };
        if let Some(language) = opentui::syntax::filetype_for_info_string(info)
            && !languages.contains(&language)
        {
            languages.push(language);
        }
    }
    languages
}

/// Map the configured wrap mode onto the fork's text wrap.
pub(super) fn preview_wrap(mode: crate::browser::geometry::WrapMode) -> opentui::prelude::WrapMode {
    match mode {
        crate::browser::geometry::WrapMode::None => opentui::prelude::WrapMode::None,
        crate::browser::geometry::WrapMode::Char => opentui::prelude::WrapMode::Char,
        crate::browser::geometry::WrapMode::Word => opentui::prelude::WrapMode::Word,
    }
}

/// The header rows one paint actually reserves.
pub(super) fn info_rows(paint: &crate::shell::preview_view::InfoPaint<'_>) -> u16 {
    u16::from(paint.name.is_some())
        + u16::from(paint.path.is_some())
        + u16::from(paint.details.is_some())
        + u16::from(paint.divider)
}

/// One muted details line for the header.
pub(super) fn details_text(
    path: &Path,
    folder: bool,
    facts: Option<crate::preview::HeaderFacts>,
    content: Option<&crate::preview::PreviewContent>,
    size_units: crate::config::SizeUnits,
) -> String {
    if folder {
        let count = match content {
            Some(crate::preview::PreviewContent::Folder(folder)) => folder.summary.total,
            _ => 0,
        };
        return format!("Folder · {count} items");
    }
    let kind = crate::preview::kind_label(path, folder);
    let size = facts.map_or_else(String::new, |facts| crate::text::format_size(facts.size, size_units));
    let modified = facts.and_then(|facts| facts.modified).map_or_else(String::new, |modified| {
        crate::shell::list::format_modified(Some(modified), std::time::SystemTime::now())
    });
    let parts: Vec<&str> =
        [kind, size.as_str(), modified.as_str()].into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}
