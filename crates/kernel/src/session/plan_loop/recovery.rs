use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use detached_core::adapters::{self, Config, CouncilStart, PROVIDERS};
use detached_core::backend::{self, Spec};
use detached_core::error::Error;
use detached_core::run_record::Store;
use detached_core::sessions::plan_loop::{Guard, Recovery, StepReport};
use gpui::{App, AsyncApp};

use crate::blocking;

use super::super::Sessions;
use super::{Launch, Phase, Progress, Run, busy, launch_run, notice};

pub(crate) fn recover(cx: &mut App) {
    cx.global_mut::<Sessions>().recovering_plans = true;
    let core = crate::core(cx).clone();
    let load = blocking::run(cx, move || {
        let mut seen = HashSet::new();
        let mut active = Vec::new();
        let mut errors = Vec::new();
        for repo in core.all_repos() {
            let result = (|| {
                let store = Arc::new(Store::open(&core, Path::new(&repo.path))?);
                if !store
                    .plan_store()
                    .is_some_and(|path| seen.insert(path.to_owned()))
                {
                    return Ok::<_, Error>(());
                }
                for saved in store.active_plans::<(Launch, Progress)>()? {
                    match saved {
                        Ok((id, (launch, progress))) => {
                            let checkout = Store::open(&core, Path::new(&launch.plan.repo));
                            match checkout {
                                Ok(checkout) if checkout.plan_store() == store.plan_store() => {
                                    active.push((id, launch, store.clone(), progress));
                                }
                                _ => errors.push(Error::Other(format!(
                                    "Plan {id} no longer has its recorded checkout {}.",
                                    launch.plan.repo
                                ))),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                errors.push(e);
            }
        }
        (active, errors)
    });
    crate::spawn(cx, async move |cx| {
        let (active, errors) = load.await;
        cx.update(|cx| {
            cx.global_mut::<Sessions>().recovering_plans = false;
            for error in errors {
                notice(cx, format!("Could not read a plan checkpoint. {error}"));
            }
            for (id, launch, store, progress) in active {
                let provider = PROVIDERS.iter().copied().find(|p| p.id == launch.provider);
                if let Some(provider) = provider
                    && !busy(cx, &launch.plan.repo)
                    && (1..=launch.plan.steps.len()).contains(&progress.step.index)
                    && progress.step.plan == id
                    && (!matches!(progress.phase, Phase::Dispatched { .. })
                        || progress.step.attempts > 0)
                {
                    let mut spec = Spec::new(provider, &launch.plan.repo, backend::Kind::Chat);
                    spec.model.clone_from(&launch.model);
                    spec.effort.clone_from(&launch.effort);
                    spec.validate_choices = true;
                    drop(launch_run(cx, id, launch, spec, store, progress, None));
                } else {
                    notice(
                        cx,
                        format!("Could not recover plan {id} in {}.", launch.plan.repo),
                    );
                }
            }
        });
    })
    .detach();
}

impl Run {
    pub(super) async fn recover_dispatch(
        &self,
        cx: &mut AsyncApp,
        report: Option<StepReport>,
        dispatch: String,
        head: String,
        guard: &Guard,
    ) -> Result<Recovery, Error> {
        cx.update(|cx| {
            let core = crate::core(cx).clone();
            let launch = self.launch.clone();
            let plan_id = self.id.clone();
            let store = self.store.clone();
            let (guard, provider) = (guard.clone(), self.spec.provider);
            blocking::run(cx, move || {
                check_recovery_policy(&core)?;
                guard.check(&launch.plan.guard(&core, &launch.owner, provider)?)?;
                let recovered =
                    launch
                        .plan
                        .recover(&core, &launch.owner, &head, &dispatch, report)?;
                if let Recovery::Rerun {
                    backup: Some(prefix),
                    ..
                } = &recovered
                {
                    let _ = store.record_plan_ref(&plan_id, prefix);
                }
                Ok::<_, Error>(recovered)
            })
        })
        .await
    }
}

pub(super) fn check_recovery_policy(core: &detached_core::state::AppState) -> Result<(), Error> {
    let config: Config = core
        .get_settings()
        .block(adapters::BLOCK)
        .unwrap_or_default();
    if config.council == CouncilStart::Never {
        return Err(Error::Other(
            "Settings no longer allow the plan to start workers.".into(),
        ));
    }
    Ok(())
}
