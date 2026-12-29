//! Observable tests for the preview domain invariants.

use super::folder::read_folder;
use super::read::{PrivilegedRead, read_child_head, read_child_head_deadline, read_file};
use super::{
    BINARY_PROBE, ContentKey, FOLDER_CAP, FolderEntry, FolderEntryKind, InfoMode, MediaKind, PreviewContent, TEXT_HEAD,
    TextHead, code_filetype, header_rows, is_markdown, is_text_like, media_kind,
};
use crate::config::preview::{EntryStyle, TreeStyle};
use crate::sys::file::CappedRead;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempTree {
    root: PathBuf,
}

impl TempTree {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-preview-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&root).expect("the temporary directory should be created");
        Self { root }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct NoPrivilege;

impl PrivilegedRead for NoPrivilege {
    fn read(&self, _path: &Path, _cap: usize) -> Option<CappedRead> {
        None
    }
}

struct FakePrivilege(Vec<u8>);

impl PrivilegedRead for FakePrivilege {
    fn read(&self, _path: &Path, cap: usize) -> Option<CappedRead> {
        Some(CappedRead { bytes: self.0.iter().copied().take(cap).collect(), truncated: self.0.len() > cap })
    }
}

/// Write one uncompressed tar with the given members.
fn tar_archive(tree: &TempTree, name: &str, members: &[(&str, &[u8])]) -> PathBuf {
    let path = tree.join(name);
    let file = std::fs::File::create(&path).expect("the tar file");
    let mut builder = tar::Builder::new(file);
    for (member, data) in members {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(data.len()).expect("a size"));
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, *member, *data).expect("the member");
    }
    builder.finish().expect("the tar finishes");
    path
}

/// One archive address for an inner path.
fn archive_address(archive: &Path, inner: &str) -> PathBuf {
    PathBuf::from(crate::fs::archive::scheme::format(archive, Path::new(inner)))
}

/// Spawn one shell program with piped stdout, as the privileged read does.
fn spawn_head(program: &str) -> Child {
    Command::new("sh")
        .arg("-c")
        .arg(program)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the test program should spawn")
}

#[test]
fn a_child_larger_than_the_cap_yields_a_truncated_head_not_none() {
    let mut child = spawn_head("head -c 200000 /dev/zero");
    let read = read_child_head(&mut child, 4096).expect("a capped head survives the child's SIGPIPE");
    assert_eq!(read.bytes.len(), 4096);
    assert!(read.truncated);
}

#[test]
fn a_child_of_exactly_the_cap_reports_complete() {
    let mut child = spawn_head("head -c 4096 /dev/zero");
    let read = read_child_head(&mut child, 4096).expect("the child's output is readable");
    assert_eq!(read.bytes.len(), 4096);
    assert!(!read.truncated, "the probe found end of file, so the read is complete");
}

#[test]
fn a_failing_child_with_no_output_yields_none() {
    let mut child = spawn_head("exit 1");
    assert!(read_child_head(&mut child, 4096).is_none());
}

#[test]
fn a_wedged_child_is_killed_at_the_deadline() {
    let mut child = spawn_head("exec sleep 30");
    let started = std::time::Instant::now();
    assert!(
        read_child_head_deadline(&mut child, 4096, Duration::from_millis(100)).is_none(),
        "a child that never writes is abandoned at the deadline"
    );
    assert!(started.elapsed() < Duration::from_secs(5), "the deadline returns promptly");
    assert!(child.try_wait().expect("the child state reads").is_some(), "the child was reaped");
}

#[test]
fn a_wedged_child_after_writing_keeps_its_head() {
    let mut child = spawn_head("printf head; exec sleep 30");
    let read = read_child_head_deadline(&mut child, 4096, Duration::from_millis(120))
        .expect("a timed-out child keeps the bytes it already wrote");
    assert_eq!(read.bytes, b"head");
    assert!(read.truncated, "the timeout left the head incomplete");
    assert!(child.try_wait().expect("the child state reads").is_some(), "the child was reaped");
}

#[test]
fn a_zero_size_proc_file_is_read_instead_of_empty() {
    let path = Path::new("/proc/self/status");
    if !path.exists() {
        return;
    }
    let (_, content) = read_file(path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    let PreviewContent::Text { head } = content else {
        panic!("a proc status file previews as text");
    };
    assert!(head.text.contains("Name:"), "the zero-size stat did not hide the content: {:?}", head.text);
}

#[test]
fn markdown_is_decided_by_extension_only() {
    assert!(is_markdown(Path::new("notes.md")));
    assert!(is_markdown(Path::new("NOTES.MARKDOWN")));
    assert!(is_markdown(Path::new("page.mdx")));
    assert!(!is_markdown(Path::new("notes.txt")));
    assert!(!is_markdown(Path::new("md")));
}

#[test]
fn media_kind_uses_the_thumbnail_extension_table() {
    assert_eq!(media_kind(Path::new("a.png")), Some(MediaKind::Image));
    assert_eq!(media_kind(Path::new("a.svg")), Some(MediaKind::Image));
    assert_eq!(media_kind(Path::new("a.mp4")), Some(MediaKind::Video));
    assert_eq!(media_kind(Path::new("a.txt")), None);
    assert_eq!(media_kind(Path::new("noext")), None);
}

#[test]
fn a_known_binary_category_is_not_text_like() {
    assert!(is_text_like(Path::new("main.rs")), "code is text");
    assert!(is_text_like(Path::new("notes.md")));
    assert!(is_text_like(Path::new("plainfile")), "an extensionless file is probed");
    assert!(!is_text_like(Path::new("a.png")));
    assert!(!is_text_like(Path::new("a.mp4")));
    assert!(!is_text_like(Path::new("a.zip")));
    assert!(!is_text_like(Path::new("a.pdf")));
}

#[test]
fn the_code_filetype_comes_from_the_fork_table() {
    assert_eq!(code_filetype(Path::new("main.rs")), Some("rust"));
    assert_eq!(code_filetype(Path::new("README")), None);
}

#[test]
fn the_content_key_names_every_changing_input() {
    let base = ContentKey::new(PathBuf::from("a.txt"), Some(Duration::from_secs(1)), 10, 100);
    assert_eq!(base, base.clone());
    assert_ne!(base, ContentKey::new(PathBuf::from("b.txt"), Some(Duration::from_secs(1)), 10, 100));
    assert_ne!(base, ContentKey::new(PathBuf::from("a.txt"), Some(Duration::from_secs(2)), 10, 100));
    assert_ne!(base, ContentKey::new(PathBuf::from("a.txt"), Some(Duration::from_secs(1)), 11, 100));
    assert_ne!(base, ContentKey::new(PathBuf::from("a.txt"), Some(Duration::from_secs(1)), 10, 101));
    assert_eq!(base.path(), Path::new("a.txt"));
    assert_eq!(base.cap(), 100);
}

#[test]
fn info_none_hides_every_header_row() {
    assert_eq!(header_rows(InfoMode::None, true, true), 0);
    assert_eq!(header_rows(InfoMode::Name, false, true), 2);
    assert_eq!(header_rows(InfoMode::Name, false, false), 1);
    assert_eq!(header_rows(InfoMode::Path, true, true), 3);
    assert_eq!(header_rows(InfoMode::Both, true, true), 4);
}

#[test]
fn the_reader_caps_and_reports_truncation() {
    let tree = TempTree::new();
    let path = tree.join("big.txt");
    std::fs::write(&path, vec![b'x'; TEXT_HEAD + 50]).expect("the file should be written");
    let (key, content) = read_file(&path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    assert_eq!(key.size(), u64::try_from(TEXT_HEAD + 50).expect("small"));
    let PreviewContent::Text { head } = content else {
        panic!("the file is text");
    };
    assert!(head.truncated);
    assert_eq!(head.text.len(), TEXT_HEAD);
}

#[test]
fn a_nul_byte_in_the_probe_prefix_is_binary() {
    let tree = TempTree::new();
    let path = tree.join("small.png.bin");
    let mut bytes = vec![b'a'; BINARY_PROBE - 1];
    bytes.push(0);
    std::fs::write(&path, bytes).expect("the file should be written");
    let (_, content) = read_file(&path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    assert_eq!(content, PreviewContent::Binary);
}

#[test]
fn invalid_utf8_decodes_lossily_instead_of_failing() {
    let tree = TempTree::new();
    let path = tree.join("latin1.txt");
    std::fs::write(&path, [b'h', b'i', 0xff, 0xfe]).expect("the file should be written");
    let (_, content) = read_file(&path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    let PreviewContent::Text { head } = content else {
        panic!("the bytes are text");
    };
    assert!(head.text.starts_with("hi"));
    assert!(head.text.contains('\u{fffd}'));
}

#[test]
fn an_empty_file_is_empty() {
    let tree = TempTree::new();
    let path = tree.join("empty.txt");
    std::fs::write(&path, b"").expect("the file should be written");
    let (_, content) = read_file(&path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    assert_eq!(content, PreviewContent::Empty);
}

#[test]
fn a_missing_file_is_unreadable_quietly() {
    let tree = TempTree::new();
    let (key, content) = read_file(&tree.join("gone.txt"), TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    assert_eq!(key.path(), tree.join("gone.txt"));
    let PreviewContent::Unreadable { reason } = content else {
        panic!("a missing file is unreadable");
    };
    assert_eq!(reason, "The file is gone.");
}

#[test]
fn an_archive_member_without_an_index_is_unreadable() {
    let path = Path::new("archive:///tmp/a.zip!/member.txt");
    let (_, content) = read_file(path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    let PreviewContent::Unreadable { reason } = content else {
        panic!("an archive member is not a file");
    };
    assert!(reason.contains("Archive previews"));
}

#[test]
fn archive_file_members_settle_as_text_markdown_and_binary() {
    let tree = TempTree::new();
    let archive = tar_archive(
        &tree,
        "members.tar",
        &[("notes.txt", b"hello\n"), ("readme.md", b"# Title\n"), ("blob.bin", b"a\0b")],
    );
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let read = |inner: &str| {
        let address = archive_address(&archive, inner);
        read_file(&address, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(false)).1
    };
    assert_eq!(
        read("notes.txt"),
        PreviewContent::Text { head: TextHead { text: "hello\n".to_owned(), truncated: false } }
    );
    assert!(
        matches!(read("readme.md"), PreviewContent::Markdown { text, truncated: false } if text == "# Title\n"),
        "a Markdown member renders as Markdown"
    );
    assert_eq!(read("blob.bin"), PreviewContent::Binary, "the NUL probe still decides");
}

#[test]
fn an_archive_directory_projects_its_children() {
    let tree = TempTree::new();
    let archive = tar_archive(&tree, "folder.tar", &[("dir/a.txt", b"a"), ("dir/sub/b.md", b"# b"), ("top.txt", b"t")]);
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let address = archive_address(&archive, "dir");
    let (_, content) = read_file(&address, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(false));
    let PreviewContent::Folder(folder) = content else {
        panic!("an archive directory projects a folder");
    };
    assert_eq!(folder.summary.total, 2);
    assert_eq!(folder.summary.folders, 1);
    assert_eq!(folder.summary.files, 1);
    let names: Vec<&str> = folder.entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, vec!["sub", "a.txt"], "folders first, then by name");
    let FolderEntryKind::Folder { children, .. } = &folder.entries[0].kind else {
        panic!("sub is a folder");
    };
    assert_eq!(children.len(), 1, "the nested child is projected within the budget");
    assert_eq!(children[0].name, "b.md");
}

#[test]
fn an_archive_file_previews_its_root_as_a_folder() {
    let tree = TempTree::new();
    let archive = tar_archive(&tree, "root.tar", &[("dir/a.txt", b"a"), ("top.txt", b"t")]);
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let (key, content) = read_file(&archive, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(false));
    assert_eq!(key.path(), archive.as_path(), "the key names the archive file for the runtime cache match");
    let PreviewContent::Folder(folder) = content else {
        panic!("an archive file projects its root folder");
    };
    assert_eq!(folder.summary.total, 2);
    assert_eq!(folder.summary.folders, 1);
    assert_eq!(folder.summary.files, 1);
    let names: Vec<&str> = folder.entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, vec!["dir", "top.txt"], "folders first, then by name");
}

#[test]
fn a_cancelled_archive_preview_keeps_the_binary_fallback() {
    let tree = TempTree::new();
    let archive = tar_archive(&tree, "cancelled.tar", &[("a.txt", b"a")]);
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let (_, content) = read_file(&archive, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(true));
    assert_eq!(content, PreviewContent::Binary, "a superseded index build settles as the old fallback");
}

#[test]
fn a_file_named_zip_that_is_not_an_archive_keeps_the_binary_fallback() {
    let tree = TempTree::new();
    let path = tree.join("not-really.zip");
    std::fs::write(&path, b"plain text\n").expect("the file should be written");
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let (_, content) = read_file(&path, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(false));
    assert_eq!(content, PreviewContent::Binary);
}

#[test]
fn media_inside_an_archive_stays_a_message() {
    let tree = TempTree::new();
    let archive = tar_archive(&tree, "media.tar", &[("image.png", b"\x89PNG\r\n")]);
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let address = archive_address(&archive, "image.png");
    let (_, content) = read_file(&address, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(false));
    let PreviewContent::Unreadable { reason } = content else {
        panic!("an image member is a message");
    };
    assert!(reason.contains("Media inside archives"), "{reason}");
}

#[test]
fn an_archive_member_head_stops_at_the_cap() {
    let tree = TempTree::new();
    let big = vec![b'x'; TEXT_HEAD + 50];
    let archive = tar_archive(&tree, "big.tar", &[("big.txt", &big)]);
    let cache = crate::fs::archive::ArchiveIndexCache::default();
    let address = archive_address(&archive, "big.txt");
    let (_, content) = read_file(&address, TEXT_HEAD, &NoPrivilege, Some(&cache), &AtomicBool::new(false));
    let PreviewContent::Text { head } = content else {
        panic!("a big text member is text");
    };
    assert!(head.truncated);
    assert_eq!(head.text.len(), TEXT_HEAD);
}

#[test]
fn a_markdown_file_settles_as_markdown() {
    let tree = TempTree::new();
    let path = tree.join("notes.md");
    std::fs::write(&path, "# Title\n\nBody\n").expect("the file should be written");
    let (_, content) = read_file(&path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    let PreviewContent::Markdown { text, truncated } = content else {
        panic!("markdown is rendered as markdown");
    };
    assert!(text.starts_with("# Title"));
    assert!(!truncated);
}

#[test]
fn a_denied_open_uses_one_quiet_privileged_read() {
    if crate::sys::proc::uid() == 0 {
        return;
    }
    let tree = TempTree::new();
    let path = tree.join("secret.txt");
    std::fs::write(&path, b"secret").expect("the file should be written");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("the mode should set");

    let (_, content) = read_file(&path, TEXT_HEAD, &FakePrivilege(b"secret".to_vec()), None, &AtomicBool::new(false));
    let PreviewContent::Text { head } = content else {
        panic!("the privileged read settles as text");
    };
    assert_eq!(head.text, "secret");

    let (_, denied) = read_file(&path, TEXT_HEAD, &NoPrivilege, None, &AtomicBool::new(false));
    assert_eq!(denied, PreviewContent::Unreadable { reason: "Permission denied.".to_owned() });

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("the mode restores");
}

#[test]
fn a_folder_read_counts_sorts_and_projects() {
    let tree = TempTree::new();
    let folder = tree.join("folder");
    std::fs::create_dir_all(folder.join("sub")).expect("the folder should create");
    std::fs::write(folder.join("b.txt"), b"b").expect("the file should write");
    std::fs::write(folder.join(".hidden"), b"h").expect("the file should write");
    std::fs::write(folder.join("sub/one"), b"1").expect("the file should write");
    std::fs::write(folder.join("sub/two"), b"2").expect("the file should write");

    let preview = read_folder(&folder, FOLDER_CAP).expect("the folder should read");
    assert_eq!(preview.summary.total, 3);
    assert_eq!(preview.summary.folders, 1);
    assert_eq!(preview.summary.files, 2);
    assert_eq!(preview.summary.hidden, 1);
    assert!(!preview.summary.capped);

    let first = preview.entries.first().expect("an entry");
    assert_eq!(first.name, "sub");
    let FolderEntryKind::Folder { children, capped } = &first.kind else {
        panic!("sub is a folder");
    };
    assert_eq!(children.len(), 2, "the children are read");
    assert!(!capped);

    let tree_lines = preview.lines(EntryStyle::Tree, TreeStyle::Line);
    let list_lines = preview.lines(EntryStyle::List, TreeStyle::Line);
    assert!(tree_lines.len() > list_lines.len(), "the tree shows nested entries and the list does not");
    assert!(tree_lines.first().is_some_and(|line| line.text.starts_with("├─ sub/")));
    assert!(tree_lines.iter().any(|line| line.text.starts_with("│  ├─ ")), "children are indented: {tree_lines:?}");
    assert!(tree_lines.last().is_some_and(|line| line.text.starts_with("└─")));
    assert!(!list_lines.first().is_some_and(|line| line.text.contains("─")));
}

#[test]
fn a_tree_stops_at_its_depth_limit() {
    let tree = TempTree::new();
    let folder = tree.join("deep");
    std::fs::create_dir_all(folder.join("a/b/c")).expect("the folder should create");
    std::fs::write(folder.join("a/b/c/d"), b"d").expect("the file should write");

    let preview = read_folder(&folder, FOLDER_CAP).expect("the folder should read");
    let text = preview
        .lines(EntryStyle::Tree, TreeStyle::Line)
        .into_iter()
        .map(|line| line.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("a/"), "{text}");
    assert!(text.contains("b/"), "{text}");
    assert!(text.contains("c/"), "{text}");
    assert!(!text.contains('d'), "the fourth level is past the cap: {text}");
}

#[test]
fn a_tree_shares_one_entry_budget() {
    fn count(entries: &[FolderEntry]) -> usize {
        entries
            .iter()
            .map(|entry| {
                1 + match &entry.kind {
                    FolderEntryKind::Folder { children, .. } => count(children),
                    FolderEntryKind::File => 0,
                }
            })
            .sum()
    }

    let tree = TempTree::new();
    let folder = tree.join("budget");
    std::fs::create_dir_all(folder.join("sub/inner")).expect("the folder should create");
    for index in 0..10 {
        std::fs::write(folder.join("sub").join(format!("f{index}")), b"x").expect("the file should write");
        std::fs::write(folder.join("sub/inner").join(format!("g{index}")), b"y").expect("the file should write");
    }

    let preview = read_folder(&folder, 5).expect("the folder should read");
    assert!(count(&preview.entries) <= 5, "the whole tree stays in the budget");
}

#[test]
fn a_folder_read_stops_at_its_cap() {
    let tree = TempTree::new();
    let folder = tree.join("many");
    std::fs::create_dir_all(&folder).expect("the folder should create");
    for index in 0..5 {
        std::fs::write(folder.join(format!("f{index}")), b"x").expect("the file should write");
    }
    let preview = read_folder(&folder, 2).expect("the folder should read");
    assert!(preview.summary.capped);
    assert_eq!(preview.summary.total, 2);
    assert_eq!(preview.entries.len(), 2);
    assert_eq!(preview.summary.folders, 0);
}

#[test]
fn a_missing_folder_is_an_error() {
    let tree = TempTree::new();
    assert!(read_folder(&tree.join("nope"), FOLDER_CAP).is_err());
}

fn folder(name: &str, children: Vec<FolderEntry>) -> FolderEntry {
    FolderEntry { name: name.to_owned(), kind: FolderEntryKind::Folder { children, capped: false } }
}

fn file(name: &str) -> FolderEntry {
    FolderEntry { name: name.to_owned(), kind: FolderEntryKind::File }
}

fn project(entries: Vec<FolderEntry>, tree: TreeStyle) -> String {
    let preview = super::FolderPreview { summary: super::FolderSummary::default(), entries };
    let mut text = String::from("my-app\n");
    let lines: Vec<String> = preview.lines(EntryStyle::Tree, tree).into_iter().map(|line| line.text).collect();
    text.push_str(&lines.join("\n"));
    text
}

#[test]
fn the_rounded_projection_matches_the_plan_fixture() {
    let entries = vec![
        folder("public", vec![file("favicon.ico"), file("robots.txt")]),
        folder("src", vec![folder("components", vec![file("Button.tsx"), file("Navbar.tsx")]), file("App.tsx")]),
    ];
    let expected = "\
my-app
╭─ public/
│  ╭─ favicon.ico
│  ╰─ robots.txt
╰─ src/
   ╭─ components/
   │  ╭─ Button.tsx
   │  ╰─ Navbar.tsx
   ╰─ App.tsx";
    assert_eq!(project(entries, TreeStyle::Rounded), expected);
}

#[test]
fn the_hybrid_projection_matches_the_plan_fixture() {
    let entries = vec![
        file("package.json"),
        folder("public", vec![file("favicon.ico"), file("robots.txt")]),
        file("README.md"),
        folder(
            "src",
            vec![
                file("App.tsx"),
                folder("components", vec![file("Button.tsx"), file("Footer.tsx"), file("Navbar.tsx")]),
                file("index.css"),
                file("main.tsx"),
                folder("pages", vec![file("About.tsx"), file("Home.tsx")]),
            ],
        ),
    ];
    let expected = "\
my-app
╭── package.json
├── public/
│   ╭── favicon.ico
│   ╰── robots.txt
├── README.md
╰── src/
    ╭── App.tsx
    ├── components/
    │   ╭── Button.tsx
    │   ├── Footer.tsx
    │   ╰── Navbar.tsx
    ├── index.css
    ├── main.tsx
    ╰── pages/
        ╭── About.tsx
        ╰── Home.tsx";
    assert_eq!(project(entries, TreeStyle::Hybrid), expected);
}

#[test]
fn the_ascii_projection_matches_the_plan_fixture() {
    let entries = vec![
        folder("public", vec![file("favicon.ico"), file("robots.txt")]),
        folder("src", vec![folder("components", vec![file("Button.tsx"), file("Navbar.tsx")]), file("App.tsx")]),
    ];
    let expected = "\
my-app
|-- public/
|   |-- favicon.ico
|   `-- robots.txt
`-- src/
    |-- components/
    |   |-- Button.tsx
    |   `-- Navbar.tsx
    `-- App.tsx";
    assert_eq!(project(entries, TreeStyle::Ascii), expected);
}

#[test]
fn the_folder_summary_is_optional_and_owns_the_separator() {
    let preview = super::FolderPreview {
        summary: super::FolderSummary { total: 2, folders: 1, files: 1, hidden: 1, capped: true },
        entries: vec![folder("src", Vec::new()), file("a.txt")],
    };
    assert!(preview.summary_lines(false).is_empty(), "off leaves the tree on row zero");
    let lines = preview.summary_lines(true);
    assert_eq!(lines[0], "2 items · 1 folder · 1 file");
    assert_eq!(lines[1], "1 hidden item");
    assert_eq!(lines[2], format!("Stopped at {FOLDER_CAP} entries."));
    assert_eq!(lines[3], "", "the blank separator belongs to the summary");
}

#[test]
fn every_tree_style_projects_the_same_entries_in_the_same_order() {
    let entries = || {
        vec![folder("src", vec![folder("components", vec![file("Button.tsx")]), file("App.tsx")]), file("README.md")]
    };
    let shape = |tree: TreeStyle| -> Vec<(String, u16, bool)> {
        let preview = super::FolderPreview { summary: super::FolderSummary::default(), entries: entries() };
        preview.lines(EntryStyle::Tree, tree).into_iter().map(|line| (line.name, line.depth, line.folder)).collect()
    };
    let line = shape(TreeStyle::Line);
    assert_eq!(line.iter().map(|(_, depth, _)| *depth).collect::<Vec<_>>(), vec![0, 1, 2, 1, 0]);
    for tree in [TreeStyle::Rounded, TreeStyle::Hybrid, TreeStyle::Ascii] {
        assert_eq!(shape(tree), line, "{tree:?} keeps the same entries and order");
    }
}
