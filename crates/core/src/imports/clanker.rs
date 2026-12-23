//! Clanker persists one JSON snapshot per conversation. A rename may update
//! only the .meta.json sidecar. Neither file is a stream of model events.
use super::*;

const DIR: &str = ".clanker/conversations";

fn content(value: &V) -> String {
    if let Some(parts) = value.as_array() {
        return parts
            .iter()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => part["text"].as_str(),
                Some("image_url" | "image") => Some("[image omitted]"),
                _ => part.as_str(),
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    value.as_str().unwrap_or_default().to_owned()
}

fn snapshot(store: &Store, key: &str) -> Result<(String, Session)> {
    valid(key)?;
    let path = store.resolve_path(&Path::new(DIR).join(format!("{key}.json")))?;
    ensure!(
        path.is_file(),
        "Clanker conversation {key} not found in this workspace"
    );
    let data: V = read(&path)?;
    let mut session = Session::default();
    for msg in data["messages"]
        .as_array()
        .context("Invalid Clanker snapshot")?
    {
        let role = match msg["type"].as_str().or_else(|| msg["role"].as_str()) {
            Some("human" | "user") => "user",
            Some("ai" | "assistant") => "assistant",
            _ => continue,
        };
        add(&mut session, role, content(&msg["content"]));
    }
    ensure!(!session.history.is_empty(), "No messages found");
    let meta = store
        .resolve_path(&path.with_extension("meta.json"))
        .ok()
        .filter(|p| p.is_file())
        .and_then(|p| read::<V>(&p).ok())
        .unwrap_or_default();
    session.name = [&meta["title"], &data["title"], &data["metadata"]["title"]]
        .into_iter()
        .filter_map(V::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("untitled"))
        .unwrap_or_default()
        .to_owned();
    let date = [
        &meta["updated_at"],
        &data["updated_at"],
        &data["created_at"],
        &data["metadata"]["created_at"],
    ]
    .into_iter()
    .find_map(V::as_str)
    .unwrap_or_default();
    Ok((date.to_owned(), session))
}

pub(super) fn list(store: &Store) -> Result<Vec<(String, String)>> {
    let dir = store.resolve_path(Path::new(DIR))?;
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut list = vec![];
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let Some(key) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
            continue;
        };
        // Sidecars, interrupted writes and cleared sessions are not choices.
        if let Ok((date, session)) = snapshot(store, key) {
            list.push((date, key.to_owned(), session.suggested_name()));
        }
    }
    list.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(list
        .into_iter()
        .map(|(_, key, title)| (key, title))
        .collect())
}

pub(super) fn import(store: &Store, key: &str) -> Result<Session> {
    let (_, mut session) = snapshot(store, key)?;
    session.id = id();
    store.save(&session)?;
    store.session(&session.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_valid_snapshots_once_and_preserves_renames_and_prose() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().into(), tmp.path().join("profile")).unwrap();
        assert!(store.imports("clanker").unwrap().is_empty());
        let dir = store.root.join(DIR);
        fs::create_dir_all(&dir).unwrap();
        let snapshot = json!({
            "id":"abcd1234", "title":"Initial", "updated_at":"2025-10-01", "model":"old-provider",
            "messages":[
                {"type":"system","content":"internal"},
                {"type":"human","content":"first question"},
                {"type":"ai","content":"","tool_calls":[{"name":"hidden"}]},
                {"type":"tool","content":"raw output"},
                {"type":"ai","content":"**First** answer", "tool_calls":[{"args":"hidden"}]},
                {"type":"human","content":["check",{"type":"image_url","image_url":"private data"}]},
                {"type":"ai","content":[{"type":"thinking","text":"private reasoning"},{"type":"text","text":"OK"}]}
            ]
        }).to_string();
        fs::write(dir.join("abcd1234.json"), &snapshot).unwrap();
        fs::write(
            dir.join("abcd1234.meta.json"),
            r#"{"title":"Parser review","updated_at":"2025-12-01"}"#,
        )
        .unwrap();
        fs::write(dir.join("legacy.json"), r#"{"metadata":{"title":"Older"},"updated_at":"2025-11-01","messages":[{"role":"user","content":"hi"},{"role":"assistant","content":"hello"}]}"#).unwrap();
        fs::write(dir.join("legacy.meta.json"), "{").unwrap();
        fs::write(dir.join("orphan.meta.json"), r#"{"title":"Orphan"}"#).unwrap();
        fs::write(dir.join("empty.json"), r#"{"messages":[]}"#).unwrap();
        fs::write(dir.join("broken.json"), "{").unwrap();
        assert_eq!(
            store.imports("clanker").unwrap(),
            vec![
                ("abcd1234".into(), "Parser review".into()),
                ("legacy".into(), "Older".into())
            ]
        );
        assert!(store.import("clanker", "empty").is_err());
        assert!(store.import("clanker", "broken").is_err());
        assert!(store.import("clanker", "../abcd1234").is_err());
        assert!(store.sessions().unwrap().is_empty());
        let session = store.import("clanker", "abcd1234").unwrap();
        assert_ne!(session.id, "abcd1234");
        assert_eq!(session.name, "Parser review");
        assert!(session.model.is_empty());
        assert_eq!(
            session.transcript,
            vec![
                ("You".into(), "first question".into()),
                ("Ultron".into(), "**First** answer".into()),
                ("You".into(), "check\n[image omitted]".into()),
                ("Ultron".into(), "OK".into())
            ]
        );
        let saved = store.session("Parser review").unwrap();
        assert_eq!(saved.history.len(), 4);
        assert_eq!(saved.transcript, session.transcript);
        let duplicate = store.import("clanker", "abcd1234").unwrap();
        assert_ne!(session.id, duplicate.id);
        assert_eq!(duplicate.name, "Parser review (2)");
        assert_eq!(
            fs::read_to_string(dir.join("abcd1234.json")).unwrap(),
            snapshot
        );
        assert_eq!(store.import("clanker", "legacy").unwrap().history.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_links_outside_the_conversations_directory() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().into(), tmp.path().join("profile")).unwrap();
        let dir = store.root.join(DIR);
        fs::create_dir_all(&dir).unwrap();
        let external = tmp.path().join("outside.json");
        fs::write(
            &external,
            r#"{"messages":[{"type":"human","content":"secret"}],"title":"private"}"#,
        )
        .unwrap();
        symlink(&external, dir.join("outside.json")).unwrap();
        assert!(store.imports("clanker").unwrap().is_empty());
        assert!(store.import("clanker", "outside").is_err());
        fs::write(
            dir.join("fallback.json"),
            r#"{"title":"Untitled","messages":[{"type":"human","content":"first prompt"}]}"#,
        )
        .unwrap();
        symlink(external, dir.join("fallback.meta.json")).unwrap();
        assert_eq!(
            store.import("clanker", "fallback").unwrap().name,
            "first prompt"
        );
    }
}
