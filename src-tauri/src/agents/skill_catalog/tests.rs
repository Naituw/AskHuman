use super::discover::{finish, Source};
use super::*;
use serde_json::json;
use std::fs;

struct Fixture {
    dir: tempfile::TempDir,
    source: Source,
    cwd: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cwd = dir.path().join("repo/subdir");
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        Self {
            source: Source {
                root: home.join("agent"),
                home,
                executable: None,
            },
            dir,
            cwd,
        }
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn disk(&self, kind: AgentKind) -> Catalog {
        finish(self.source.scan(kind, &self.cwd), kind)
    }
}

fn names(catalog: &Catalog) -> Vec<&str> {
    catalog.entries.iter().map(|e| e.name.as_str()).collect()
}

#[test]
fn yaml_quoted_comment_folded_and_literal_fields() {
    let (header, body) = frontmatter::parse(concat!(
        "\u{feff}---\r\n",
        "name: 'it''s # a skill' # ignored\r\n",
        "description: >- # folded\r\n",
        "  First line\r\n",
        "  second line # part of the block\r\n",
        "user-invocable: false # CLI-only exclusion\r\n",
        "disable-slash-command: true\r\n",
        "disable-model-invocation: true\r\n",
        "alwaysApply: TRUE\r\n",
        "metadata:\r\n",
        "  name: unrelated\r\n",
        "---\r\n",
        "Private instructions",
    ));
    assert_eq!(header.name.as_deref(), Some("it's # a skill"));
    assert_eq!(
        header.description.as_deref(),
        Some("First line second line # part of the block")
    );
    assert_eq!(header.user_invocable, Some(false));
    assert!(header.disable_slash_command && header.disable_model_invocation && header.always_apply);
    assert_eq!(body, "Private instructions");

    for (indicator, expected) in [
        ("|", "First\nsecond\n"),
        ("|-", "First\nsecond"),
        (">", "First second\n"),
    ] {
        let text = format!(
            "---\nname: \"a\\\"b\" # comment\ndescription: {indicator}\n  First\n  second\n---"
        );
        let (header, _) = frontmatter::parse(&text);
        assert_eq!(header.name.as_deref(), Some("a\"b"));
        assert_eq!(header.description.as_deref(), Some(expected));
    }
}

#[test]
fn claude_prioritizes_user_and_skill_entries_and_ignores_agents_directory() {
    let f = Fixture::new();
    f.write(
        "repo/.claude/skills/review/SKILL.md",
        "---\ndescription: Project\n---\n",
    );
    let preferred = f.write(
        "home/agent/skills/review/SKILL.md",
        "---\ndescription: User\n---\n",
    );
    f.write("home/agent/commands/review.md", "Legacy");
    f.write(
        "repo/.claude/commands/nested/check.md",
        "\n\r\n  Check the build\nFull command body",
    );
    f.write(
        "repo/.claude/skills/private/SKILL.md",
        "---\nuser-invocable: false\n---\n",
    );
    f.write(
        "repo/.agents/skills/unrelated/SKILL.md",
        "Hidden from Claude",
    );
    f.write(
        "repo/.claude/skills/group/nested/SKILL.md",
        "Only direct skill folders",
    );
    let catalog = f.disk(AgentKind::Claude);
    assert_eq!(names(&catalog), ["check", "review"]);
    assert_eq!(
        catalog.entries[0].description.as_deref(),
        Some("Check the build")
    );
    assert_eq!(catalog.entries[0].origin, SkillOrigin::CommandMd);
    assert_eq!(catalog.entries[1].path, preferred);
}

#[test]
fn cursor_scans_compatible_roots_and_filters_builtin_metadata_and_managed_rules() {
    let f = Fixture::new();
    for (vendor, name) in [
        (".cursor", "cursor"),
        (".agents", "shared"),
        (".claude", "claude"),
        (".codex", "codex"),
        (".grok", "grok"),
    ] {
        f.write(&format!("repo/{vendor}/skills/{name}/SKILL.md"), "Body");
    }
    f.write("repo/.cursor/commands/check.md", "Check");
    f.write("repo/.claude/commands/group/nested.md", "Excluded");
    f.write("home/.grok/skills/interaction-protocol/SKILL.md", "Managed");
    f.write("home/agent/skills-cursor/.kits/tool/SKILL.md", "Hidden");
    f.write(
        "home/agent/skills-cursor/private/SKILL.md",
        "---\nuser-invocable: false\n---",
    );
    f.write(
        "home/agent/skills-cursor/rules/SKILL.md",
        "---\nalwaysApply: true\n---",
    );
    f.write(
        "home/agent/skills-cursor/builtin/SKILL.md",
        "---\ndisable-model-invocation: true\n---",
    );
    let catalog = f.disk(AgentKind::Cursor);
    assert_eq!(
        names(&catalog),
        ["check", "claude", "codex", "cursor", "grok", "shared", "builtin"]
    );
    assert_eq!(catalog.entries.last().unwrap().scope, SkillScope::Builtin);
}

#[test]
fn antigravity_precedence_and_invocability() {
    let f = Fixture::new();
    f.write("repo/_agent/skills/review/SKILL.md", "Project");
    f.write("home/agent/config/skills/review/SKILL.md", "User");
    f.write("home/.agents/skills/review/SKILL.md", "User alias");
    f.write(
        "home/agent/antigravity-cli/builtin/skills/review/SKILL.md",
        "Builtin",
    );
    f.write(
        "repo/.agents/skills/internal/SKILL.md",
        "---\ndisable-slash-command: true\n---",
    );
    f.write(
        "repo/.agent/skills/internal2/SKILL.md",
        "---\nuser-invocable: false\n---",
    );
    f.write(
        "repo/_agents/skills/manual/SKILL.md",
        "---\ndisable-model-invocation: true\n---",
    );
    let catalog = f.disk(AgentKind::Antigravity);
    assert_eq!(names(&catalog), ["manual", "review"]);
    assert_eq!(catalog.entries[1].scope, SkillScope::Project);
}

#[test]
fn pi_loads_markdown_and_local_settings_and_requires_description() {
    let f = Fixture::new();
    let root = f.write(
        "repo/subdir/.pi/skills/review.md",
        "---\ndescription: From cwd\n---",
    );
    f.write(
        "repo/.pi/skills/review/SKILL.md",
        "---\ndescription: From root\n---",
    );
    f.write(
        "home/agent/skills/review.md",
        "---\ndescription: From user\n---",
    );
    f.write("repo/.agents/skills/no-description/SKILL.md", "Only body");
    f.write(
        "repo/.agents/skills/shared/SKILL.md",
        "---\ndescription: Shared\n---",
    );
    f.write("repo/.pi/custom/one.md", "---\ndescription: Custom\n---");
    f.write("repo/.pi/settings.json", r#"{"skills":["custom/one.md"]}"#);
    f.write("home/custom/two.md", "---\ndescription: Home custom\n---");
    f.write("home/agent/settings.json", r#"{"skills":["~/custom"]}"#);
    let catalog = f.disk(AgentKind::Pi);
    assert_eq!(names(&catalog), ["one", "review", "shared", "two"]);
    assert_eq!(catalog.entries[1].path, root);
}

#[test]
fn codex_disk_fallback_skips_unrelated_config_roots() {
    let f = Fixture::new();
    let expected = f.write("repo/.agents/skills/local/SKILL.md", "Body");
    f.write("home/.agents/skills/user/SKILL.md", "Body");
    f.write("home/agent/skills/.system/system/SKILL.md", "Body");
    f.write("home/agent/skills/local/SKILL.md", "Overridden");
    f.write("repo/.codex/skills/not-loaded/SKILL.md", "Body");
    let catalog = f.source.load(AgentKind::Codex, &f.cwd, false);
    assert_eq!(names(&catalog), ["local", "user", "system"]);
    assert_eq!(catalog.entries[0].path, expected);
    assert_eq!(catalog.entries[2].scope, SkillScope::Builtin);
}

#[test]
fn grok_disk_fallback_keeps_nested_skills_and_legacy_commands() {
    let f = Fixture::new();
    let existing = f.write("repo/subdir/.grok/commands/check.md", "Nearest");
    f.write("repo/.grok/skills/check/SKILL.md", "Lower priority");
    f.write("repo/.claude/skills/group/tool/SKILL.md", "Body");
    f.write("home/.cursor/commands/cursor.md", "Body");
    f.write(
        "home/agent/skills/interaction-protocol/SKILL.md",
        "---\nname: renamed\n---",
    );
    f.write(
        "repo/.agents/skills/internal/SKILL.md",
        "---\nuser-invocable: false\n---",
    );
    let catalog = f.disk(AgentKind::Grok);
    assert_eq!(names(&catalog), ["check", "tool", "cursor"]);
    assert_eq!(catalog.entries[0].path, existing);
}

#[test]
fn discovery_bounds_directory_count_depth_file_reads_and_public_results() {
    let f = Fixture::new();
    for n in 0..1001 {
        fs::create_dir_all(f.dir.path().join(format!("repo/.agents/skills/dir-{n:04}"))).unwrap();
    }
    f.write("repo/.agents/skills/group/a/b/c/d/SKILL.md", "Too deep");
    f.write("repo/.agents/skills/group/a/b/c/SKILL.md", "Depth four");
    let oversized = "x".repeat(64 * 1024);
    f.write(
        "repo/.agents/skills/large/SKILL.md",
        &format!("---\nname: {oversized}\n---"),
    );
    for n in 0..203 {
        f.write(&format!("repo/.agents/skills/dir-{n:04}/SKILL.md"), "Body");
    }
    let catalog = f.disk(AgentKind::Codex);
    assert!(catalog.truncated);
    assert!(!names(&catalog).contains(&"d"));
    // Check depth and read bounds in a separate root that did not exhaust its directory budget.
    f.write("home/agent/skills/outer/a/b/c/SKILL.md", "Depth four");
    f.write("home/agent/skills/outer/a/b/c/d/SKILL.md", "Too deep");
    f.write(
        "home/agent/skills/large/SKILL.md",
        &format!("---\nname: {oversized}\n---"),
    );
    let catalog = f.disk(AgentKind::Codex);
    assert!(names(&catalog).contains(&"c"));
    assert!(names(&catalog).contains(&"large"));
    assert!(!names(&catalog).contains(&"d"));
    let dto = catalog.result(AgentKind::Codex, LaunchTarget::Terminal);
    assert_eq!(dto.skills.len(), 200);
    assert!(dto.truncated);
    let json = serde_json::to_value(dto).unwrap();
    assert_eq!(json["deliveryMode"], "nativeMulti");
    assert_eq!(
        json["skills"][0],
        json!({"name": "dir-0000", "scope": "project"})
    );
}

#[cfg(unix)]
#[test]
fn symlink_directories_are_followed_once_per_root_and_cycles_end() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let skill = f.write("outside/shared/SKILL.md", "External");
    let root = f.dir.path().join("repo/.agents/skills");
    fs::create_dir_all(&root).unwrap();
    symlink(skill.parent().unwrap(), root.join("first")).unwrap();
    symlink(skill.parent().unwrap(), root.join("second")).unwrap();
    symlink(&root, skill.parent().unwrap().join("back")).unwrap();
    assert_eq!(names(&f.disk(AgentKind::Codex)), ["first"]);
}

#[test]
fn cache_shares_same_key_and_force_refreshes_and_ttl_expires() {
    fn key() -> CacheKey {
        CacheKey {
            kind: AgentKind::Claude,
            route: LaunchTarget::Terminal,
            effective_home: PathBuf::from("/fixture/home"),
            cwd: PathBuf::from("/fixture/project"),
        }
    }
    let cache = Cache::default();
    std::thread::scope(|scope| {
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let leader = scope.spawn(|| {
            cache.get(key(), false, move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Catalog::default()
            })
        });
        started_rx.recv().unwrap();
        let follower = scope.spawn(|| cache.get(key(), false, || panic!("duplicate load")));
        release_tx.send(()).unwrap();
        assert!(Arc::ptr_eq(
            &leader.join().unwrap(),
            &follower.join().unwrap()
        ));
    });
    let current = cache.get(key(), false, || panic!("unexpected refresh"));
    let updated = cache.get(key(), true, Catalog::default);
    assert!(!Arc::ptr_eq(&current, &updated));
    let slot = cache.0.lock().unwrap().get(&key()).unwrap().clone();
    slot.lock().unwrap().as_mut().unwrap().0 -= TTL;
    assert!(!Arc::ptr_eq(
        &updated,
        &cache.get(key(), false, Catalog::default)
    ));
}

#[test]
fn selection_resolves_in_request_order_deduplicates_and_rejects_misses() {
    let f = Fixture::new();
    f.write("repo/.claude/skills/a/SKILL.md", "A");
    f.write("repo/.claude/skills/b/SKILL.md", "B");
    let catalog = f.disk(AgentKind::Claude);
    let resolved = resolve_names(&catalog, &["b".into(), "a".into(), "b".into()]).unwrap();
    assert_eq!(
        resolved.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["b", "a"]
    );
    assert_eq!(
        resolve_names(&catalog, &["b".into(), "missing".into()]),
        Err("skillUnavailable".into())
    );
    for invalid in [
        vec!["bad\0name".into()],
        vec!["bad\nname".into()],
        vec!["a".into(); 9],
    ] {
        assert_eq!(
            resolve_selected_skills(AgentKind::Claude, LaunchTarget::Terminal, &f.cwd, &invalid),
            Err("skillUnavailable".into())
        );
    }
}

fn skill(name: &str) -> SkillEntry {
    SkillEntry {
        name: name.into(),
        display_name: None,
        description: None,
        path: PathBuf::from(format!("/skills/{name}/SKILL.md")),
        scope: SkillScope::Project,
        origin: SkillOrigin::SkillMd,
        invoke_name: name.into(),
    }
}

#[test]
fn all_nine_launch_routes_compose_prompts_and_guide_without_inlining() {
    use AgentKind::*;
    use LaunchTarget::*;
    let skills = [skill("a"), skill("b")];
    let secondary = r#"[Also read and follow skill: b ("/skills/b/SKILL.md")]"#;
    let guided = r#"[Read and follow skills: a ("/skills/a/SKILL.md"), b ("/skills/b/SKILL.md")]"#;
    for (kind, route, expected) in [
        (Codex, Desktop, "$a $b\n\nMy task".to_owned()),
        (Codex, Terminal, "$a $b\n\nMy task".to_owned()),
        (Antigravity, Terminal, "/a /b My task".to_owned()),
        (Grok, Terminal, "/a /b My task".to_owned()),
        (Claude, Terminal, format!("/a My task\n\n{secondary}")),
        (Pi, Terminal, format!("/skill:a My task\n\n{secondary}")),
        (Antigravity, Desktop, format!("My task\n\n{guided}")),
        (Cursor, Desktop, format!("My task\n\n{guided}")),
        (Cursor, Terminal, format!("My task\n\n{guided}")),
    ] {
        assert_eq!(
            compose_task_prompt(kind, route, &skills, "My task", &[], &[]),
            expected
        );
    }
    assert_eq!(
        compose_task_prompt(Pi, Terminal, &skills[..1], "", &[], &[]),
        "/skill:a"
    );
    assert_eq!(
        compose_task_prompt(Pi, Terminal, &skills, "", &[], &[]),
        format!("/skill:a {secondary}")
    );
    assert_eq!(
        compose_task_prompt(Cursor, Terminal, &skills, "", &[], &[]),
        guided.trim_matches(['[', ']'])
    );
    assert_eq!(derive_clean_title("", &skills).as_deref(), Some("/a, /b"));
    assert_eq!(
        derive_clean_title(" \nFirst line\nSecond", &skills).as_deref(),
        Some("First line")
    );
    assert_eq!(
        derive_clean_title(&"👋".repeat(81), &skills)
            .unwrap()
            .chars()
            .count(),
        80
    );
    assert_eq!(derive_clean_title("text", &[]), None);
}

#[test]
fn pi_skill_only_attachments_are_separated_by_one_ascii_space() {
    let f = Fixture::new();
    let file = f.write("file.md", "Attachment");
    let skills = [skill("review"), skill("test")];
    let rendered = compose_task_prompt(
        AgentKind::Pi,
        LaunchTarget::Terminal,
        &skills,
        "",
        &[file.to_string_lossy().into_owned()],
        &["Earlier warning".into()],
    );
    assert_eq!(rendered.split_once(' ').unwrap().0, "/skill:review");
    assert!(rendered.starts_with("/skill:review Attachments (local file paths):\n"));
    assert!(rendered.ends_with(r#"[Also read and follow skill: test ("/skills/test/SKILL.md")]"#));
    assert!(rendered.contains("Earlier warning"));
}

#[cfg(unix)]
#[test]
fn grok_inspect_uses_an_isolated_socket_and_cwd_and_falls_back_on_failure() {
    use std::os::unix::fs::PermissionsExt;

    let mut f = Fixture::new();
    f.write("repo/subdir/fixture-marker", "Cwd");
    f.write("repo/.grok/skills/fallback/SKILL.md", "Disk");
    let script = f.write("fake-grok", r#"#!/bin/sh
set -eu
[ "$1" = inspect ] && [ "$2" = --json ] && [ "$3" = --leader-socket ]
[ -d "$(dirname "$4")" ] && [ -f fixture-marker ]
cat <<'JSON'
{"skills":[
    {"name":"review","description":"First line\nsecond","source":{"type":"project","path":".grok/skills/review/SKILL.md"},"userInvocable":true,"invocableAs":"/repo:review"},
    {"name":"hidden","source":{"type":"user","path":"/user/hidden/SKILL.md"},"userInvocable":false},
    {"name":"renamed","source":{"type":"user","path":"/user/skills/interaction-protocol/SKILL.md"}}
]}
JSON
"#);
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    f.source.executable = Some(script.clone());
    let catalog = f.source.load(AgentKind::Grok, &f.cwd, false);
    assert_eq!(names(&catalog), ["review"]);
    let entry = &catalog.entries[0];
    assert_eq!(entry.path, f.cwd.join(".grok/skills/review/SKILL.md"));
    assert_eq!(entry.description.as_deref(), Some("First line second"));
    assert_eq!(
        compose_task_prompt(
            AgentKind::Grok,
            LaunchTarget::Terminal,
            &catalog.entries,
            "",
            &[],
            &[]
        ),
        "/repo:review"
    );
    fs::write(script, "#!/bin/sh\nexit 2\n").unwrap();
    assert_eq!(
        names(&f.source.load(AgentKind::Grok, &f.cwd, true)),
        ["fallback"]
    );
}
