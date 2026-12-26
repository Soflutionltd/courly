use super::*;
use crate::Role;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, text).expect("write");
}

/// Every message by folder: its folder's path, its id header and whether
/// it was read.
fn all(source: &mut MailFiles) -> Vec<(String, String, bool)> {
    let mut found = Vec::new();
    for folder in source.folders().expect("folders") {
        for message in source.scan(&folder.key).expect("scan") {
            let Octets::Message(raw) = source.read(&folder.key, message.id).expect("read") else {
                panic!("a scanned message reads");
            };
            assert_eq!(raw.len() as u64, message.size);
            found.push((
                folder.path.join("/"),
                message.message_id.unwrap_or_default(),
                message.seen,
            ));
        }
    }
    found
}

fn row(folder: &str, id: &str, seen: bool) -> (String, String, bool) {
    (folder.into(), id.into(), seen)
}

const MBOX: &str = "From alice@example.com Mon Dec  2 10:00:00 2024\n\
From: alice@example.com\n\
Message-ID: <m1@example.com>\n\
\n\
Hello!\n\
From the desk of Alice\n\
>From here on\n\
>>From nested quote\n\
\n\
From - Tue Dec  3 11:00:00 2024\n\
From: bob@example.com\n\
Message-ID: <m2@example.com>\n\
X-Mozilla-Status: 0000\n\
\n\
Second body\n";

#[test]
fn an_mbox_splits_at_its_separators_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("Projects.mbox");
    write(&path, MBOX);
    let mut source = MailFiles::open(&path).expect("open");
    let folder = source.folders().expect("folders").remove(0);
    assert_eq!(folder.path, ["Projects"]);
    let messages = source.scan(&folder.key).expect("scan");
    assert_eq!(messages.len(), 2);
    assert!(messages[0].seen);
    assert!(!messages[1].seen, "X-Mozilla-Status: 0000 means unread");
    let Octets::Message(first) = source.read(&folder.key, 1).expect("read") else {
        panic!("the first message reads");
    };
    assert!(first.ends_with(
        b"\r\n\r\nHello!\r\nFrom the desk of Alice\r\nFrom here on\r\n>From nested quote\r\n"
    ));
    assert_eq!(source.read(&folder.key, 3).expect("read"), Octets::Gone);
}

#[test]
fn a_changed_file_changes_its_folder_s_stamp() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("Projects.mbox");
    let stamp = || {
        let mut source = MailFiles::open(&path).expect("open");
        source.folders().expect("folders")[0].stamp
    };
    write(&path, MBOX);
    let before = stamp();
    assert_eq!(stamp(), before);
    write(&path, &MBOX.replace("Second body", "Second body, longer"));
    assert_ne!(stamp(), before);
}

#[test]
fn apple_thunderbird_and_maildir_trees_keep_their_folders() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let message = |id: &str| format!("From: a@example.com\nMessage-ID: <{id}@ex>\n\nBody\n");

    write(&root.join("loose.eml"), &message("loose"));
    let apple = message("apple");
    write(&root.join("Work.mbox/Info.plist"), "<plist/>");
    write(
        &root.join("Work.mbox/3F2504E0-4F89-11D3-9A0C-0305E82C3301/Data/1/2/Messages/101.emlx"),
        &format!(
            "{}\n{apple}<plist><dict><key>flags</key><integer>0</integer></dict></plist>",
            apple.len()
        ),
    );
    let mbox = |id: &str| format!("From - Mon Dec  2 10:00:00 2024\n{}", message(id));
    write(&root.join("Sent"), &mbox("sent"));
    write(&root.join("Clients"), &mbox("clients"));
    write(&root.join("Clients.msf"), "// index");
    write(&root.join("Clients.sbd/v1.2"), &mbox("nested"));
    write(&root.join("Server/cur/17.M1:2,S"), &message("read"));
    write(&root.join("Server/new/18.M2"), &message("new"));
    write(&root.join("Server/tmp/19.M3"), &message("unfinished"));
    write(
        &root.join("Server/.Old.Envoy&AOk-s/cur/20.M4:2,"),
        &message("old"),
    );
    write(&root.join("notes.txt"), "From my notes: nothing at 10:00\n");

    let mut source = MailFiles::open(root).expect("open");
    let folders = source.folders().expect("folders");
    let role = |name: &str| {
        let folder = folders.iter().find(|folder| folder.path == [name]);
        folder.expect("folder").role
    };
    assert_eq!(role("INBOX"), Some(Role::Inbox));
    assert_eq!(role("Sent"), Some(Role::Sent));
    assert_eq!(role("Clients"), None);
    assert_eq!(
        all(&mut source),
        [
            row("INBOX", "<loose@ex>", true),
            row("Clients", "<clients@ex>", true),
            row("Clients/v1.2", "<nested@ex>", true),
            row("Sent", "<sent@ex>", true),
            row("Server", "<read@ex>", true),
            row("Server", "<new@ex>", false),
            row("Server/Old/Envoy\u{e9}s", "<old@ex>", false),
            row("Work", "<apple@ex>", false),
        ]
    );
}

#[test]
fn a_message_deleted_since_the_scan_is_gone_not_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("a.eml");
    write(&path, "Message-ID: <a@ex>\n\nBody");
    let mut source = MailFiles::open(dir.path()).expect("open");
    let key = source.folders().expect("folders").remove(0).key;
    assert_eq!(source.scan(&key).expect("scan").len(), 1);
    fs::remove_file(&path).expect("remove");
    assert_eq!(source.read(&key, 1).expect("read"), Octets::Gone);
}
