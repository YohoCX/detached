//! The accounts of the places where code lives, in Settings.

use detached_core::api;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Seed};

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};

/// Settings › Accounts, with "Fake GitLab" and "Fake GitHub", whose tokens are `token`.
fn accounts(place: Place, token: Option<&str>) -> (Person, Forge) {
    let mut forge = None;
    let mut me = Person::at(place, |sb| {
        let user = "tester".into();
        let projects = vec![];
        forge = Some(common::forge(sb, Seed { user, projects }));
        let all = api::list_accounts(&sb.state).unwrap();
        if let Some(token) = token {
            sb.state.tokens.set(&all[0].id, token).unwrap();
        }
    });
    me.press("Settings");
    me.press("Connections");
    (me, forge.unwrap())
}

fn all_signed_in(me: &mut Person, n: usize) {
    let is = |look: &Look| look.times("Signed in as tester") == n;
    me.comes_to(&format!("not {n} signed in"), is);
}

everywhere!(an_account_is_added_once_its_token_works, |place| {
    let (me, forge) = &mut accounts(place, None);
    all_signed_in(me, 2);
    me.press("Add account");
    me.press("Service");
    me.press("GitLab self-hosted");
    me.goes_into("Address");
    me.types("http://forge.example.com");
    me.goes_into("Token");
    me.types("nope");
    me.press("Connect");
    me.sees("The address starts with https://");
    me.goes_into("Address");
    me.key("secondary-a");
    me.types(&forge.gitlab());
    me.press("Connect");
    me.sees("The service did not take this token");
    all_signed_in(me, 2);
    me.goes_into("Token");
    me.key("secondary-a");
    me.types("gitlab-token");
    me.key("enter");
    all_signed_in(me, 3);
    me.sees_no("New account");
});

/// Fills the form of a new account; it is not sent yet.
fn fills(me: &mut Person, forge: &Forge, token: &str) {
    me.press("Add account");
    me.press("Service");
    me.press("GitLab self-hosted");
    me.goes_into("Address");
    me.types(&forge.gitlab());
    me.goes_into("Token");
    me.types(token);
}

everywhere!(what_was_typed_outlives_a_closed_form_that_failed, |place| {
    let (me, forge) = &mut accounts(place, None);
    all_signed_in(me, 2);
    fills(me, forge, "nope");
    me.press_and_at_once("Connect", &["escape"]);
    me.sees("The service did not take this token");
    me.press("Dismiss");
    me.press("Add account");
    me.finds_written(&forge.gitlab());
    me.sees("The service did not take this token");
});

everywhere!(
    an_account_connected_late_leaves_another_form_alone,
    |place| {
        let (me, forge) = &mut accounts(place, None);
        all_signed_in(me, 2);
        fills(me, forge, "gitlab-token");
        forge.delay(700);
        me.press_and_at_once("Connect", &["escape"]);
        me.press_by("Fake GitHub", "Edit");
        me.goes_into("Name");
        me.types(" at work");
        forge.delay(0);
        me.stands_still();
        me.finds_written("Fake GitHub at work");
        me.press("Save");
        all_signed_in(me, 3);
    }
);

everywhere!(a_token_that_died_is_told_until_there_is_another, |place| {
    let (me, _forge) = &mut accounts(place, Some("dead"));
    me.sees("The token no longer works");
    me.sees("A token no longer works");
    me.press("New token");
    me.goes_into("Token");
    me.types("gitlab-token");
    me.press("Save");
    all_signed_in(me, 2);
    me.sees_no("A token no longer works");
});

everywhere!(an_account_is_renamed_and_removed, |place| {
    let (me, _forge) = &mut accounts(place, None);
    all_signed_in(me, 2);
    me.press_by("Fake GitHub", "Edit");
    me.goes_into("Name");
    me.types(" at work");
    me.press("Save");
    me.sees("Fake GitHub at work");
    all_signed_in(me, 2);
    me.press_by("Fake GitLab", "Remove");
    me.sees("Remove Fake GitLab?");
    me.press("Cancel");
    me.sees("Fake GitLab");
    me.press_by("Fake GitLab", "Remove");
    me.press_by("Its token is deleted.", "Remove");
    me.sees_no("Fake GitLab");
    me.sees("Fake GitHub at work");
});

everywhere!(a_file_of_accounts_that_cannot_be_read_is_told_of, |place| {
    let me = &mut Person::at(place, |sb| {
        std::fs::write(sb.state.config_dir.join("accounts.json"), "{").unwrap();
    });
    me.press("Settings");
    me.press("Connections");
    me.sees("accounts.json");
    me.press("Network");
    me.sees("Let other computers in");
});

everywhere!(
    an_account_added_elsewhere_is_there_when_one_comes_back,
    |place| {
        let (me, _forge) = &mut accounts(place, None);
        all_signed_in(me, 2);
        me.looks_away();
        let input = AccountInput {
            id: None,
            provider: Provider::Github,
            base_url: "https://github.com".into(),
            username: "me".into(),
            label: "Mine".into(),
            token: None,
        };
        api::save_account(&me.sb.state, input).unwrap();
        me.comes_back();
        me.sees("Mine");
    }
);

everywhere!(settings_are_read_when_git_cannot_be_run, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let none = sb.path("no-git").display().to_string();
        api::set_git_path(&sb.state, Some(none)).unwrap();
    });
    me.press("Settings");
    me.press("Connections");
    me.sees("Add account");
    me.press("Repositories");
    me.sees("Every repository uses these settings.");
});

#[test]
fn accounts_are_read_once_the_line_is_back() {
    let mut forge = None;
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        let user = "tester".into();
        let projects = vec![];
        forge = Some(common::forge(sb, Seed { user, projects }));
    });
    me.loses_the_line();
    me.press("Settings");
    me.press("Connections");
    me.comes_to_rest();
    me.has_the_line_again();
    all_signed_in(me, 2);
}

everywhere!(
    a_failed_account_removal_keeps_its_reason_after_reload,
    |place| {
        let (me, _forge) = &mut accounts(place, None);
        all_signed_in(me, 2);
        let settings = me.sb.state.config_dir.join("settings.json");
        let _ = std::fs::remove_file(&settings);
        std::fs::create_dir(&settings).unwrap();
        let expected = detached_core::store::atomic(&settings, b"{}")
            .unwrap_err()
            .to_string();
        me.press_by("Fake GitLab", "Remove");
        me.press_by("Its token is deleted.", "Remove");
        me.sees_no("Remove Fake GitLab?");
        me.sees(&expected);
        let look = me.stands_still();
        assert!(
            look.times(&expected) > 0,
            "removal failure was wiped after reload{}",
            look.describe()
        );
        assert!(look.times("Fake GitLab") > 0, "{}", look.describe());
        std::fs::remove_dir(&settings).unwrap();
        me.press_by("Fake GitLab", "Remove");
        me.press_by("Its token is deleted.", "Remove");
        me.sees_no("Fake GitLab");
        me.sees_no(&expected);
    }
);

#[test]
fn accounts_are_read_when_a_machine_connects_for_the_first_time() {
    struct Host(gpui_kit::VisualTestContext);
    impl Drop for Host {
        fn drop(&mut self) {
            self.0.quit();
        }
    }
    let host_sb = detached_core::git::testutil::Sandbox::new();
    let repos = host_sb.path("repos");
    std::fs::create_dir(&repos).unwrap();
    api::add_folder(&host_sb.state, None, repos.display().to_string()).unwrap();
    let _forge = common::forge(
        &host_sb,
        Seed {
            user: "tester".into(),
            projects: vec![],
        },
    );
    let ws = api::get_settings(&host_sb.state).workspaces[0].id.clone();
    let mut me = Person::at(Place::Here, |_| {});
    let mut host = Host(common::boot_app(&mut me.cx.new_app(), &host_sb));
    let line = common::Line::to(&mut host.0);
    line.cut();
    let dial = line.dial();
    me.cx.update(|_, cx| {
        let open = move || std::future::ready(dial());
        let remote = kernel::remote::Remote::connect("home".into(), ws, open, cx);
        detached_app::remote::register_host("Home".into(), remote.clone(), cx);
        detached_app::remote::switch_to_host(remote, cx);
    });
    me.press("Settings");
    me.press("Connections");
    me.sees("Home cannot be reached now");
    line.mend(&mut me.cx);
    all_signed_in(&mut me, 2);
    me.sees_no("Home cannot be reached now");
}

#[test]
fn a_late_account_save_does_not_steal_focus_after_closing_settings() {
    let mut forge = None;
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        forge = Some(common::forge(
            sb,
            Seed {
                user: "tester".into(),
                projects: vec![],
            },
        ));
    });
    let forge = forge.unwrap();
    me.press("New chat");
    me.sees("What should we work on");
    me.press("Settings");
    me.press("Connections");
    all_signed_in(me, 2);
    fills(me, &forge, "gitlab-token");
    let held = me.work_waits();
    me.press("Connect");
    me.cx.update(|_, cx| detached_app::settings::close(cx));
    me.press_field("Message");
    me.types("still ");
    drop(held);
    let core = me.cx.read(|cx| kernel::core(cx).clone());
    me.comes_to("account save did not finish", |_| {
        api::list_accounts(&core).unwrap().len() == 3
    });
    me.stands_still();
    me.types("in chat");
    me.finds_written("still in chat");
}
