//! What a person does with the app, found and pressed by the words on the screen; see
//! `docs/TESTING.md`.

#[path = "person/accounts.rs"]
mod accounts;
#[path = "person/agents.rs"]
mod agents;
#[path = "person/answers.rs"]
mod answers;
#[path = "person/around.rs"]
mod around;
#[path = "person/asks.rs"]
mod asks;
#[path = "person/branches.rs"]
mod branches;
#[path = "person/budgets.rs"]
mod budgets;
#[path = "person/chats.rs"]
mod chats;
mod common;
#[path = "person/composer.rs"]
mod composer;
// A council only reads, in a sandbox native Windows has not.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "person/council.rs"]
mod council;
#[path = "person/diffs.rs"]
mod diffs;
#[path = "person/edits.rs"]
mod edits;
#[path = "person/files.rs"]
mod files;
#[path = "person/finish.rs"]
mod finish;
#[path = "person/forms.rs"]
mod forms;
#[path = "person/frame.rs"]
mod frame;
#[path = "person/hand.rs"]
mod hand;
#[path = "person/home.rs"]
mod home;
#[path = "person/issues.rs"]
mod issues;
#[path = "person/keys.rs"]
mod keys;
#[path = "person/knowledge.rs"]
mod knowledge;
#[path = "person/lists.rs"]
mod lists;
#[path = "person/log.rs"]
mod log;
#[path = "person/looks.rs"]
mod looks;
#[path = "person/machines.rs"]
mod machines;
#[path = "person/messages.rs"]
mod messages;
#[path = "person/missions.rs"]
mod missions;
#[path = "person/names.rs"]
mod names;
#[path = "person/notices.rs"]
mod notices;
#[path = "person/pairing.rs"]
mod pairing;
#[path = "person/panel.rs"]
mod panel;
#[path = "person/past.rs"]
mod past;
#[path = "person/pipelines.rs"]
mod pipelines;
#[path = "person/places.rs"]
mod places;
#[path = "person/plugins.rs"]
mod plugins;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "person/ports.rs"]
mod ports;
#[path = "person/processes.rs"]
mod processes;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod real;
#[path = "person/repos.rs"]
mod repos;
#[path = "person/requests.rs"]
mod requests;
#[path = "person/reviews.rs"]
mod reviews;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "person/rounds.rs"]
mod rounds;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "person/rules.rs"]
mod rules;
#[path = "person/search.rs"]
mod search;
#[path = "person/settings.rs"]
mod settings;
#[path = "person/shells.rs"]
mod shells;
#[path = "person/sizes.rs"]
mod sizes;
#[path = "person/tabs.rs"]
mod tabs;
#[path = "person/tasks.rs"]
mod tasks;
#[path = "person/terminals.rs"]
mod terminals;
#[path = "person/tour.rs"]
mod tour;
#[path = "person/trees.rs"]
mod trees;
#[path = "person/updates.rs"]
mod updates;
#[path = "person/usage.rs"]
mod usage;
#[path = "person/walks.rs"]
mod walks;
#[path = "person/windows.rs"]
mod windows;
#[path = "person/work.rs"]
mod work;
#[path = "person/workers.rs"]
mod workers;
