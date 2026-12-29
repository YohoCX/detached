//! Startup retention prune off the UI thread via `blocking::run`.

use std::time::SystemTime;

use detached_core::retention::{self, Report};
use gpui::{App, Task};

use crate::blocking;

pub(crate) fn init(cx: &mut App) {
    prune_at(cx, SystemTime::now()).detach();
}

pub(crate) fn prune_at(cx: &App, now: SystemTime) -> Task<Report> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || retention::prune_at(&core, now))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use detached_core::adapters::CLAUDE;
    use detached_core::backend::{Kind, Spec};
    use detached_core::council::record::{End, Event, Record};
    use detached_core::council::run;
    use detached_core::git::runner::{Kind as GitKind, out};
    use detached_core::git::testutil::Sandbox;
    use detached_core::retention::{COUNCIL_RUN_TTL, LOOP_REF_TTL, PLUGIN_TMP_TTL};
    use detached_core::run_record::Store;
    use detached_core::testutil::claude;
    use gpui::TestAppContext;

    use super::*;
    use crate::session::tests::{boot_on, turn};
    use crate::session::{Session, State};
    use crate::{wait_for, wait_until};

    fn finish<T: 'static>(cx: &TestAppContext, task: Task<T>) -> T {
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task)
    }

    fn loop_refs(core: &detached_core::state::AppState, repo: &Path) -> Vec<String> {
        out(
            &core.env(),
            repo,
            &["for-each-ref", "--format=%(refname)", "refs/detached/loop/"],
            GitKind::Read,
        )
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
    }

    #[gpui::test]
    fn prune_drops_loop_refs_seven_days_after_plan_ends_and_keeps_active_and_recent(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("app");
        let tree = sb.git(&repo, &["rev-parse", "HEAD^{tree}"]);
        let add_pair = |prefix: &str| {
            for suffix in ["index", "tree"] {
                sb.git(&repo, &["update-ref", &format!("{prefix}{suffix}"), &tree]);
            }
        };
        let active_prefix = "refs/detached/loop/a1/b1/";
        let ended_prefix = "refs/detached/loop/a2/b2/";
        let legacy_prefix = "refs/detached/loop/a3/b3/";
        add_pair(active_prefix);
        add_pair(ended_prefix);
        add_pair(legacy_prefix);

        let plan = |id: &str| repo.join(".git/detached/loop").join(id);
        for (id, prefix, file) in [
            ("active", active_prefix, "active.json"),
            ("ended", ended_prefix, "ended"),
        ] {
            std::fs::create_dir_all(plan(id)).unwrap();
            std::fs::write(plan(id).join("refs"), format!("{prefix}\n")).unwrap();
            std::fs::write(plan(id).join(file), "").unwrap();
        }

        let folder = repo.parent().unwrap().display().to_string();
        sb.state.add_folder(None, folder).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let core = Arc::new(state);
        cx.update(|cx| crate::init(core.clone(), cx));
        wait_until(cx, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });

        let t0 = SystemTime::now();
        let before = finish(
            cx,
            cx.update(|cx| prune_at(cx, t0 + Duration::from_secs(6 * 86_400))),
        );
        assert_eq!(before.loop_refs, 0);
        assert_eq!(loop_refs(&core, &repo).len(), 6);

        let after_ended = finish(
            cx,
            cx.update(|cx| prune_at(cx, t0 + LOOP_REF_TTL + Duration::from_secs(60))),
        );
        assert_eq!(after_ended.loop_refs, 2);
        let remaining = loop_refs(&core, &repo);
        assert!(!remaining.iter().any(|r| r.starts_with(ended_prefix)));
        assert!(remaining.iter().any(|r| r.starts_with(active_prefix)));
        assert!(remaining.iter().any(|r| r.starts_with(legacy_prefix)));

        // Once the active plan finishes, its refs survive for 7 days and then prune with legacy refs.
        std::fs::remove_file(plan("active").join("active.json")).unwrap();
        std::fs::write(plan("active").join("ended"), "").unwrap();
        let t1 = SystemTime::now();
        let recent = finish(
            cx,
            cx.update(|cx| prune_at(cx, t1 + Duration::from_secs(6 * 86_400))),
        );
        assert_eq!(recent.loop_refs, 0);
        let after_all = finish(
            cx,
            cx.update(|cx| prune_at(cx, t1 + LOOP_REF_TTL + Duration::from_secs(60))),
        );
        assert_eq!(after_all.loop_refs, 4);
        assert!(loop_refs(&core, &repo).is_empty());
    }

    #[gpui::test]
    fn prune_drops_ended_council_runs_older_than_90_days_and_keeps_recent_and_unfinished(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("app");
        let old_ended = run::dir(&sb.state, &repo, "task-a", "old-ended").unwrap();
        let old_open = run::dir(&sb.state, &repo, "task-a", "old-open").unwrap();
        let recent_ended = run::dir(&sb.state, &repo, "task-b", "recent-ended").unwrap();
        Record::create(&old_ended)
            .unwrap()
            .append(1, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
        Record::create(&old_open)
            .unwrap()
            .append(1, &Event::Resumed)
            .unwrap();
        Record::create(&recent_ended)
            .unwrap()
            .append(1, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();

        let now = SystemTime::now();
        let old_time = now - COUNCIL_RUN_TTL - Duration::from_secs(60);
        for dir in [&old_ended, &old_open] {
            fs::File::options()
                .write(true)
                .open(dir.join("events.jsonl"))
                .unwrap()
                .set_modified(old_time)
                .unwrap();
        }
        let recent_time = now - Duration::from_secs(30 * 86_400);
        fs::File::options()
            .write(true)
            .open(recent_ended.join("events.jsonl"))
            .unwrap()
            .set_modified(recent_time)
            .unwrap();

        let folder = repo.parent().unwrap().display().to_string();
        sb.state.add_folder(None, folder).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });

        // Startup init pruned `old-ended` (already > 90d), or an explicit prune_at does.
        let _ = finish(cx, cx.update(|cx| prune_at(cx, now)));
        assert!(!old_ended.exists());
        assert!(old_open.exists());
        assert!(recent_ended.exists());

        // Advancing 61 more days puts `recent-ended` past 90 days and cleans its empty task dir.
        let later = finish(
            cx,
            cx.update(|cx| prune_at(cx, now + Duration::from_secs(61 * 86_400))),
        );
        assert_eq!(later.council_runs, 1);
        assert!(!recent_ended.exists());
        assert!(!recent_ended.parent().unwrap().exists());
        assert!(old_open.exists());
    }

    #[gpui::test]
    fn prune_sweeps_expired_jira_avatars_and_plugin_temp_dirs(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let cache = cx.read(|cx| crate::core(cx).cache_dir.clone());
        let avatars = cache.join("jira-avatars");
        let plugins = cache.join("plugins");
        fs::create_dir_all(&avatars).unwrap();
        fs::create_dir_all(&plugins).unwrap();

        let old_avatar = avatars.join("old.png");
        let fresh_avatar = avatars.join("fresh.png");
        fs::write(&old_avatar, b"png").unwrap();
        fs::write(&fresh_avatar, b"png").unwrap();
        let now = SystemTime::now();
        fs::File::options()
            .write(true)
            .open(&old_avatar)
            .unwrap()
            .set_modified(now - Duration::from_secs(6 * 86_400))
            .unwrap();

        let temp_dir = plugins.join("sess1.abc");
        let keep_dir = plugins.join("nodot");
        fs::create_dir_all(&temp_dir).unwrap();
        fs::create_dir_all(&keep_dir).unwrap();

        let early = finish(cx, cx.update(|cx| prune_at(cx, now)));
        assert_eq!(early.avatars, 0);
        assert_eq!(early.plugin_temps, 0);
        assert!(old_avatar.exists());
        assert!(fresh_avatar.exists());
        assert!(temp_dir.exists());

        let later = finish(
            cx,
            cx.update(|cx| prune_at(cx, now + PLUGIN_TMP_TTL + Duration::from_secs(86_400))),
        );
        assert_eq!(later.avatars, 1);
        assert_eq!(later.plugin_temps, 1);
        assert!(!old_avatar.exists());
        assert!(fresh_avatar.exists());
        assert!(!temp_dir.exists());
        assert!(keep_dir.exists());
    }

    #[gpui::test]
    fn deleting_a_chat_deletes_its_turn_records_while_startup_prune_keeps_live_turns(
        cx: &mut TestAppContext,
    ) {
        let f = boot_on(cx, &claude::fake(), &[], &CLAUDE, |_| {});
        f.list(cx);
        let open = |prompt: &str, cx: &mut TestAppContext| {
            let s =
                cx.update(|cx| Session::open(Spec::new(&CLAUDE, &f.repo, Kind::Chat), None, cx));
            wait_for(cx, Duration::from_secs(60), |cx| {
                s.read(cx).state == State::Idle
            });
            turn(&s, prompt, cx);
            let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
            (s, id)
        };
        let (a, id_a) = open("say one", cx);
        let (_b, id_b) = open("say two", cx);
        let has_turn = |id: &str| {
            Store::open(&f.core, Path::new(&f.repo))
                .unwrap()
                .turns()
                .unwrap()
                .iter()
                .any(|t| t.session == id)
        };
        wait_until(cx, |_| has_turn(&id_a) && has_turn(&id_b));

        // Startup prune never deletes turn records by age.
        let far_future = SystemTime::now() + Duration::from_secs(400 * 86_400);
        let _ = finish(cx, cx.update(|cx| prune_at(cx, far_future)));
        assert!(has_turn(&id_a));
        assert!(has_turn(&id_b));

        drop(a);
        cx.update(|_| {});
        let del = cx.update(|cx| {
            crate::session::delete(Spec::new(&CLAUDE, &f.repo, Kind::Chat), id_a.clone(), cx)
        });
        finish(cx, del).unwrap();
        assert!(!has_turn(&id_a));
        assert!(has_turn(&id_b));
    }

    #[gpui::test]
    fn prune_sweeps_expired_gate_logs_and_keeps_latest(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let dir = cx
            .read(|cx| crate::core(cx).data_dir.clone())
            .join("gate-logs")
            .join("repo-hash");
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join("gate-aaaaaaaaaaaaaaaa");
        let fresh = dir.join("gate-bbbbbbbbbbbbbbbb");
        let kept = dir.join("gate-cccccccccccccccc");
        let latest = dir.join("latest.json");
        fs::write(&old, "old\n").unwrap();
        fs::write(&fresh, "fresh\n").unwrap();
        fs::write(&kept, "kept\n").unwrap();
        fs::write(&latest, r#"{"log_id":"gate-cccccccccccccccc"}"#).unwrap();
        let now = SystemTime::now();
        let ancient = now - Duration::from_secs(100 * 86_400);
        for path in [&old, &kept, &latest] {
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(ancient)
                .unwrap();
        }
        let _ = finish(cx, cx.update(|cx| prune_at(cx, now)));
        assert!(!old.exists(), "expired gate log should be pruned");
        assert!(fresh.exists(), "fresh gate log should stay");
        assert!(latest.exists(), "latest.json should stay");
        assert!(kept.exists(), "log referenced by latest.json should stay");
    }
}
