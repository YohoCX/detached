//! Data like a person's, for `REAL=1 make drive`: thirty repositories of which several share a
//! name, long names, full lists and ten machines that do not answer.

mod agent;
mod repos;
mod work;

use std::fs;
use std::path::Path;

use detached_core::api;
use detached_core::error::Error;
use detached_core::git::testutil::Sandbox;
use detached_forge_fake::Forge;
use gpui_kit::App;
use kernel::remote::Remote;

/// Keep the forge: dropping it stops it.
pub fn seed(sb: &Sandbox) -> Forge {
    let folder = sb.path("repos");
    fs::create_dir_all(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    let all: Vec<_> = std::thread::scope(|s| {
        let makes: Vec<_> = (0..repos::NAMES.len())
            .map(|n| s.spawn(move || repos::make(sb, n)))
            .collect();
        makes.into_iter().map(|m| m.join().unwrap()).collect()
    });
    let forge = repos::forge(sb, &all);
    work::missions(sb, &all);
    work::issues(sb, &forge);
    work::settings(sb, &all[0]);
    agent::seed(sb, &all[0]);
    forge
}

pub fn machines(cx: &mut App) {
    for n in 0..10 {
        let silent = || {
            let why = "The relay refused the link after ninety seconds of trying";
            std::future::ready(Err(Error::Other(why.into())))
        };
        let host = Remote::connect(format!("machine-{n}"), "ws".into(), silent, cx);
        let name = format!("The build machine of the platform and payments teams, region {n}");
        detached_app::remote::register_host(name, host, cx);
    }
}

fn write(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// `n` letters of prose.
fn words(n: usize) -> String {
    let text = "Reads the change with the files around it, looks for what breaks for the people who use it, and says what to do about each finding. ";
    text.chars().cycle().take(n).collect()
}

fn branch(n: usize) -> String {
    let work = [
        "a-very-long-description-of-the-work-that-goes-on",
        "retry-failed-payments-and-tell-the-customer-what-happened",
        "retry-failed-payments-and-tell-the-customer-what-happened-v2",
        "fix",
    ];
    format!("feature/APP-{}-{}", 1234 + n, work[n % work.len()])
}

/// Paths alike but for their end.
fn deep(n: usize) -> String {
    let dirs = [
        "src/main/payments/providers/international/settlement/reconciliation_of_failed_attempts",
        "src/main/payments/providers/international/settlement/reconciliation_of_final_attempts",
        "src/main/checkout/components/forms/address/validation/rules/by-country-and-region",
        "packages/storefront/theme/blocks",
    ];
    let names = [
        "international_settlement_reconciliation_attempt_repository_implementation",
        "index",
        "international_settlement_reconciliation_attempt_repository_interface",
        "address-line-normalizer.with-fallback-for-missing-postal-codes.spec",
        "international_settlement_reconciliation_attempt_repository_tests",
    ];
    format!("{}/{}_{n}.ts", dirs[n % 4], names[n % 5])
}

const TITLES: [&str; 20] = [
    "Retry payments that failed at the bank and tell the customer what happened, in every service that sends money",
    "Перенести расчёт комиссий из старого монолита в отдельный сервис и сверить результаты за прошлый год",
    "Fix login",
    "Почему падает сборка на Windows после обновления зависимостей",
    "Upgrade every service to the new observability library and delete the old exporters",
    "Upgrade every service to the new observability library and delete the old dashboards",
    "APP-1234 Accessibility of the checkout form: labels, focus order, contrast and errors read aloud",
    "Rotate the signing keys without downtime",
    "Разобраться с дублями писем",
    "Move the design tokens to one package and use it in the portal, the console and the back office",
    "Flaky end-to-end tests of the refund flow on slow machines",
    "Reconciliation report as CSV, with the time zone of the merchant and not of the server",
    "Import inventory forecasts from the warehouse each night",
    "Документация для партнёров: как подключиться, как проверить подпись, что делать с ошибками",
    "Rate limits for the public API",
    "One error format for all the services, with a code, a message for people and a link to the docs",
    "Try the new compiler",
    "Webhooks: sign, retry, let a partner replay them by hand and see the last hundred",
    "Убрать мёртвый код",
    "Email templates in the languages of all our markets, with a preview for the people who write them",
];
