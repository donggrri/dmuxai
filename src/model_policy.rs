//! Enforces runner-aware model policies and defaults across DmuxAI.

use std::sync::atomic::{AtomicBool, Ordering};

static ALLOW_FAST: AtomicBool = AtomicBool::new(false);
static HIDE_FLASH: AtomicBool = AtomicBool::new(false);

/// Process-wide fast-model opt-in, set once from user config at startup (FR-3003).
pub fn set_allow_fast(value: bool) {
    ALLOW_FAST.store(value, Ordering::Relaxed);
}

pub fn allow_fast() -> bool {
    ALLOW_FAST.load(Ordering::Relaxed)
}

/// Process-wide flash-model menu filter, set once from user config at startup (FR-3921).
pub fn set_hide_flash(value: bool) {
    HIDE_FLASH.store(value, Ordering::Relaxed);
}

pub fn hide_flash() -> bool {
    HIDE_FLASH.load(Ordering::Relaxed)
}

/// Returns true when a model id or label names a flash variant (case-insensitive).
pub fn is_flash_model_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("flash")
}

/// Returns true when a model should be hidden from model menus/pickers by `[models] hide_flash` (FR-3921).
pub fn is_hidden_by_flash_filter(model_id: &str, label: &str) -> bool {
    hide_flash() && (is_flash_model_name(model_id) || is_flash_model_name(label))
}

pub const ALLOWED_MODEL: &str = "composer-2.5";

/// Role bucket aliases (all resolve to the only permitted model).
pub const ORCHESTRATOR_MODEL: &str = ALLOWED_MODEL;
pub const RESEARCH_MODEL: &str = ALLOWED_MODEL;
pub const IMPLEMENT_MODEL: &str = ALLOWED_MODEL;
pub const PLAN_REVIEW_MODEL: &str = ALLOWED_MODEL;

/// Returns true when `model_id` is exactly the allowed model (case-insensitive, trimmed).
pub fn is_allowed_model(model_id: &str) -> bool {
    model_id.trim().eq_ignore_ascii_case(ALLOWED_MODEL)
}

/// Rejects disallowed model ids used in routing, graphs, or agent defaults.
pub fn validate_model_id(model_id: &str) -> Result<(), String> {
    let trimmed = model_id.trim();
    if trimmed.is_empty() {
        return Err("model id must not be empty".to_owned());
    }
    if trimmed.to_ascii_lowercase().contains("fast") {
        return Err(format!("fast models are blocked by policy: {trimmed}"));
    }
    if !is_allowed_model(trimmed) {
        return Err(format!(
            "model {trimmed} is not allowed; only {ALLOWED_MODEL} is permitted"
        ));
    }
    Ok(())
}

/// Runner-aware validation: Cursor and AGY accept any non-fast model id unless
/// `[models] allow_fast` opts in (open runners only); opencode may use `*-free`;
/// grok and cursor may use `grok-*` ids that do not contain `fast` (FR-910, FR-911, FR-2180..2182, FR-3000..FR-3003).
pub fn validate_model_for_runner(runner: &str, model_id: &str) -> Result<(), String> {
    validate_model_for_runner_with(runner, model_id, allow_fast())
}

pub fn validate_model_for_runner_with(
    runner: &str,
    model_id: &str,
    allow_fast: bool,
) -> Result<(), String> {
    let trimmed = model_id.trim();
    let runner_key = crate::runner_id::canonical_runner_id(runner);
    if trimmed.to_ascii_lowercase().contains("fast") {
        let skip_fast = allow_fast
            && matches!(
                runner_key.as_str(),
                crate::runner_id::CURSOR_RUNNER_ID | "agy"
            );
        if !skip_fast {
            return Err(format!("fast models are blocked by policy: {trimmed}"));
        }
    }
    // FR-1460: the provider-default sentinel (no `--model`) is every
    // non-Cursor runner's own default; Cursor stays pinned to composer-2.5.
    if trimmed.eq_ignore_ascii_case(PROVIDER_DEFAULT) {
        return if default_model_for_runner(&runner_key).is_none() {
            Ok(())
        } else {
            Err(format!(
                "model {trimmed} is not allowed for {runner_key}; only {ALLOWED_MODEL} is permitted"
            ))
        };
    }
    if crate::custom_agent::is_grok_model_id(trimmed) {
        return if runner_key == "grok" || runner_key == crate::runner_id::CURSOR_RUNNER_ID {
            Ok(())
        } else {
            Err(format!(
                "model {trimmed} is not allowed for {runner_key}; only grok and cursor runners accept grok models"
            ))
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    match runner_key.as_str() {
        crate::runner_id::CURSOR_RUNNER_ID => {
            if trimmed.is_empty() {
                Err("model id must not be empty".to_owned())
            } else {
                Ok(())
            }
        }
        "agy" => {
            if trimmed.is_empty() {
                Err("model id must not be empty".to_owned())
            } else {
                Ok(())
            }
        }
        "opencode" if lower.starts_with("opencode/") && lower.ends_with("-free") => Ok(()),
        "codex" => {
            if trimmed.is_empty() {
                Err("model id must not be empty".to_owned())
            } else if !is_allowed_model(trimmed) {
                Err(format!(
                    "model {trimmed} is not allowed for codex; only {ALLOWED_MODEL} is permitted"
                ))
            } else {
                Ok(())
            }
        }
        "grok" => Err(format!(
            "model {trimmed} is not allowed for grok; only grok-* models without fast are permitted"
        )),
        other => {
            match crate::custom_agent::index_of(other).and_then(crate::custom_agent::spec_at) {
                Some(spec) => crate::custom_agent::validate_custom_model(spec, model_id),
                None => validate_model_id(model_id),
            }
        }
    }
}

/// Default model for graph nodes, subagents, and auto-routing.
pub fn default_model() -> &'static str {
    ALLOWED_MODEL
}

/// Sentinel for "let the provider pick its own default" (no `--model`).
pub const PROVIDER_DEFAULT: &str = "provider default";

/// Per-runner default when no model was selected (SPEC FR-1460): Cursor gets
/// the pinned non-fast `composer-2.5`; every other runner gets `None`
/// (provider default). Never another runner's model, never a fast model.
pub fn default_model_for_runner(runner: &str) -> Option<&'static str> {
    if crate::runner_id::canonical_runner_id(runner) == crate::runner_id::CURSOR_RUNNER_ID {
        Some(ALLOWED_MODEL)
    } else {
        None
    }
}

/// Origin of a resolved model selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSource {
    Explicit,
    Selected,
    ConfigDefault,
    RunnerDefault,
    ProviderDefault,
}

impl ModelSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelSource::Explicit => "explicit",
            ModelSource::Selected => "selected",
            ModelSource::ConfigDefault => "config_default",
            ModelSource::RunnerDefault => "runner_default",
            ModelSource::ProviderDefault => "provider_default",
        }
    }
}

/// Candidate model strings gathered from the various sources.
pub struct ModelCandidates<'a> {
    pub explicit: Option<&'a str>,
    pub selected: Option<&'a str>,
    pub config_default: Option<&'a str>,
}

/// Result of resolving a single runner's effective model.
pub struct ModelResolution {
    pub model: Option<String>,
    pub source: ModelSource,
}

impl ModelResolution {
    pub fn label(&self) -> String {
        self.model
            .clone()
            .unwrap_or_else(|| PROVIDER_DEFAULT.to_owned())
    }

    pub fn resolve(runner: &str, candidates: ModelCandidates) -> Result<Self, String> {
        // 1. explicit
        if let Some(raw) = candidates.explicit {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                match validate_model_for_runner(runner, trimmed) {
                    Ok(()) => {
                        let model = if trimmed.eq_ignore_ascii_case(PROVIDER_DEFAULT) {
                            None
                        } else {
                            Some(trimmed.to_owned())
                        };
                        return Ok(ModelResolution {
                            model,
                            source: ModelSource::Explicit,
                        });
                    }
                    Err(e) => return Err(e),
                }
            }
        }

        // 2. selected (ModelCatalog.selected)
        if let Some(raw) = candidates.selected {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && validate_model_for_runner(runner, trimmed).is_ok() {
                let model = if trimmed.eq_ignore_ascii_case(PROVIDER_DEFAULT) {
                    None
                } else {
                    Some(trimmed.to_owned())
                };
                return Ok(ModelResolution {
                    model,
                    source: ModelSource::Selected,
                });
            }
        }

        // 3. config_default (custom default_model or [runners.<id>] model)
        if let Some(raw) = candidates.config_default {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && validate_model_for_runner(runner, trimmed).is_ok() {
                let model = if trimmed.eq_ignore_ascii_case(PROVIDER_DEFAULT) {
                    None
                } else {
                    Some(trimmed.to_owned())
                };
                return Ok(ModelResolution {
                    model,
                    source: ModelSource::ConfigDefault,
                });
            }
        }

        // 4. runner default
        if let Some(m) = default_model_for_runner(runner) {
            return Ok(ModelResolution {
                model: Some(m.to_owned()),
                source: ModelSource::RunnerDefault,
            });
        }

        // 5. provider default
        Ok(ModelResolution {
            model: None,
            source: ModelSource::ProviderDefault,
        })
    }
}

/// Result of checking a resolved model against a runner's model catalog.
#[derive(Debug)]
pub enum CatalogCheck {
    NoCatalog,
    Listed,
    NotListed { hint: String },
}

pub fn check_catalog(
    model: Option<&str>,
    catalog: Option<&[String]>,
    catalog_command: Option<&str>,
) -> CatalogCheck {
    let cat = match catalog {
        Some(c) if !c.is_empty() => c,
        _ => return CatalogCheck::NoCatalog,
    };
    let m = match model {
        Some(raw) => {
            let t = raw.trim();
            if t.is_empty() {
                return CatalogCheck::NoCatalog;
            }
            t
        }
        None => return CatalogCheck::NoCatalog,
    };
    for item in cat {
        if item.trim() == m {
            return CatalogCheck::Listed;
        }
    }
    let hint = match catalog_command {
        Some(cmd) => format!(
            "model {} is not offered by '{}'; pick another model",
            m, cmd
        ),
        None => format!(
            "model {} is not offered by the runner's model list; pick another model",
            m
        ),
    };
    CatalogCheck::NotListed { hint }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc_311_only_composer_2_5_is_allowed() {
        assert!(is_allowed_model("composer-2.5"));
        assert!(is_allowed_model(" Composer-2.5 "));
        assert!(!is_allowed_model("claude-haiku-5-5-high"));
        assert!(!is_allowed_model("grok-4.7-medium-fast"));
    }

    // TC-1882 / FR-1882: Reject any model id containing fast or not equal to composer-2.5
    #[test]
    fn tc_1882_validate_rejects_fast_and_foreign_models() {
        assert!(validate_model_id("composer-2.5").is_ok());
        assert!(validate_model_id("composer-2.5-fast").is_err());
        assert!(validate_model_id("grok-4.7-medium").is_err());
        assert!(validate_model_id("claude-haiku-5-5-high").is_err());
        assert!(validate_model_id("claude-sonnet-5-5").is_err());
        assert!(validate_model_id("gpt-5").is_err());
        assert!(validate_model_id("gemini-4").is_err());
    }

    // TC-314 / FR-314
    #[test]
    fn tc_314_runner_aware_policy_allows_agy_flash_only_on_agy() {
        assert!(validate_model_for_runner("agy", "gemini-3.8-flash-medium").is_ok());
        assert!(validate_model_for_runner("agy", "composer-2.5").is_ok());
        assert!(validate_model_for_runner("agy", "gemini-4-pro").is_ok());
        assert!(validate_model_for_runner("agy", "gemini-4-argon-low").is_ok());
        assert!(validate_model_for_runner("cursor", "gemini-3.8-flash-medium").is_ok());
        assert!(validate_model_for_runner("opencode", "opencode/glm-5.3-flash-free").is_ok());
        assert!(validate_model_for_runner("cursor", "opencode/glm-5.3-flash-free").is_ok());
    }

    // TC-910 / FR-910
    #[test]
    fn tc_910_fast_models_are_rejected_for_every_runner() {
        let runners = ["cursor", "agy", "opencode", "grok", "codex"];
        let fast_ids = [
            "composer-2.5-fast",
            "grok-4.7-build-fast",
            "gemini-3-flash-fast",
            "opencode/glm-fast-free",
        ];
        for runner in runners {
            for id in fast_ids {
                let error = validate_model_for_runner(runner, id).unwrap_err();
                assert!(
                    error.contains("fast models are blocked by policy"),
                    "{runner} {id}: {error}"
                );
                assert!(error.contains(id), "{runner} {id}: {error}");
            }
        }
        assert!(validate_model_for_runner("cursor", "composer-2.5").is_ok());
        assert!(validate_model_for_runner("agy", "gemini-3.8-flash-medium").is_ok());
        assert!(validate_model_for_runner("opencode", "opencode/glm-5.3-flash-free").is_ok());
    }

    // TC-911 / FR-911
    #[test]
    fn tc_911_grok_models_are_allowed_only_for_the_grok_runner() {
        for id in ["grok-4.7", "grok-4.6", "Grok-4.7"] {
            assert!(validate_model_for_runner("grok", id).is_ok(), "{id}");
            assert!(validate_model_for_runner("GROK", id).is_ok(), "{id}");
            assert!(validate_model_for_runner("cursor", id).is_ok(), "{id}");
            assert!(validate_model_for_runner("CURSOR", id).is_ok(), "{id}");
            for runner in ["agy", "codex", "opencode"] {
                assert!(
                    validate_model_for_runner(runner, id).is_err(),
                    "{runner} {id}"
                );
            }
        }
        assert!(validate_model_for_runner("cursor", "composer-2.5").is_ok());
        assert!(validate_model_for_runner("cursor", "grok-4.7").is_ok());
        assert!(validate_model_for_runner("grok", "composer-2.5").is_err());
        assert!(validate_model_for_runner("grok", "grok").is_err());
        assert!(validate_model_for_runner("grok", "opencode/glm-5.3-flash-free").is_err());
        assert!(validate_model_for_runner("opencode", "opencode/glm-5.3-flash-free").is_ok());

        // Grok ids are rejected before any custom-agent lookup, so an unknown
        // or custom runner never accepts them (no global registry mutation).
        assert!(validate_model_for_runner("zz-grok-policy", "grok-4.7").is_err());
        assert!(validate_model_for_runner("grok", "composer-2.5").is_err());
    }

    // TC-2180 / FR-2180
    #[test]
    fn tc_2180_cursor_accepts_non_fast_models() {
        for id in [
            "grok-4.7",
            "grok-4.7-high",
            "grok-4.7-low",
            "grok-4.7-medium",
            "grok-4.7-xhigh",
            "claude-sonnet-5-5-high",
            "composer-2.5",
            "gpt-5",
        ] {
            assert!(validate_model_for_runner("cursor", id).is_ok(), "{id}");
            assert!(validate_model_for_runner("CURSOR", id).is_ok(), "{id}");
        }
    }

    // TC-2181 / FR-2181
    #[test]
    fn tc_2181_cursor_and_grok_reject_fast_models() {
        for runner in ["cursor", "grok"] {
            for id in [
                "grok-4.7-build-fast",
                "composer-2.5-fast",
                "FAST-model",
                "claude-fast-high",
            ] {
                let err = validate_model_for_runner(runner, id).unwrap_err();
                assert!(
                    err.contains("fast models are blocked by policy"),
                    "{runner} {id}: {err}"
                );
            }
        }
    }

    #[test]
    fn tc_1461_default_model_for_runner_is_per_runner() {
        assert_eq!(default_model_for_runner("cursor"), Some("composer-2.5"));
        assert_eq!(default_model_for_runner("Cursor"), Some("composer-2.5"));
        for runner in ["grok", "agy", "opencode", "codex", "custom-x"] {
            assert_eq!(default_model_for_runner(runner), None, "{runner}");
        }
        assert!(validate_model_for_runner("grok", PROVIDER_DEFAULT).is_ok());
        assert!(validate_model_for_runner("cursor", PROVIDER_DEFAULT).is_err());
        let cursor = default_model_for_runner("cursor").unwrap();
        assert!(!cursor.contains("fast"));
        assert!(validate_model_for_runner("cursor", cursor).is_ok());
    }

    // TC-1852 / FR-1852
    #[test]
    fn tc_1852_validate_model_for_runner_enforces_runner_policy() {
        // Fast models rejected for all runners
        for runner in ["cursor", "agy", "opencode", "grok", "codex"] {
            assert!(validate_model_for_runner(runner, "composer-2.5-fast").is_err());
            assert!(validate_model_for_runner(runner, "model-fast").is_err());
        }
        // Provider default allowed for non-Cursor runners, rejected for Cursor
        assert!(validate_model_for_runner("cursor", PROVIDER_DEFAULT).is_err());
        for runner in ["grok", "agy", "opencode", "codex"] {
            assert!(validate_model_for_runner(runner, PROVIDER_DEFAULT).is_ok());
        }
        // Grok models allowed on grok and cursor, rejected on others
        assert!(validate_model_for_runner("grok", "grok-4.7").is_ok());
        assert!(validate_model_for_runner("cursor", "grok-4.7").is_ok());
        assert!(validate_model_for_runner("agy", "grok-4.7").is_err());
        assert!(validate_model_for_runner("codex", "grok-4.7").is_err());
        assert!(validate_model_for_runner("opencode", "grok-4.7").is_err());
        // AGY accepts any non-fast model id (FR-3000)
        assert!(validate_model_for_runner("agy", "gemini-3.8-flash-medium").is_ok());
        assert!(validate_model_for_runner("agy", "composer-2.5").is_ok());
        assert!(validate_model_for_runner("agy", "gemini-4-pro").is_ok());
        assert!(validate_model_for_runner("agy", "claude-sonnet-5-5-high").is_ok());
        // Opencode accepts opencode/*-free
        assert!(validate_model_for_runner("opencode", "opencode/glm-5.3-flash-free").is_ok());
        assert!(validate_model_for_runner("opencode", "opencode/glm-paid").is_err());
        // Cursor accepts non-fast models
        assert!(validate_model_for_runner("cursor", "composer-2.5").is_ok());
        assert!(validate_model_for_runner("cursor", "gpt-5").is_ok());
        // Codex accepts only composer-2.5
        assert!(validate_model_for_runner("codex", "composer-2.5").is_ok());
        assert!(validate_model_for_runner("codex", "gpt-5").is_err());
    }

    // TC-1853 / FR-1853
    #[test]
    fn tc_1853_default_model_for_runner_resolves_cursor_only() {
        assert_eq!(default_model_for_runner("cursor"), Some("composer-2.5"));
        assert_eq!(default_model_for_runner("Cursor"), Some("composer-2.5"));
        for runner in ["grok", "agy", "opencode", "codex", "custom"] {
            assert_eq!(default_model_for_runner(runner), None, "{runner}");
        }
    }

    // TC-1854 / FR-1854
    #[test]
    fn tc_1854_validate_model_rejection_error_messages() {
        // Empty model id
        assert_eq!(
            validate_model_for_runner("cursor", "").unwrap_err(),
            "model id must not be empty"
        );
        // Fast models
        let fast_err = validate_model_for_runner("cursor", "any-fast").unwrap_err();
        assert_eq!(fast_err, "fast models are blocked by policy: any-fast");
        // Misrouted grok model
        let grok_misrouted = validate_model_for_runner("agy", "grok-4.7").unwrap_err();
        assert_eq!(
            grok_misrouted,
            "model grok-4.7 is not allowed for agy; only grok and cursor runners accept grok models"
        );
        // Non-grok model on grok
        let non_grok = validate_model_for_runner("grok", "composer-2.5").unwrap_err();
        assert_eq!(
            non_grok,
            "model composer-2.5 is not allowed for grok; only grok-* models without fast are permitted"
        );
        // Provider default on cursor
        let cursor_default = validate_model_for_runner("cursor", PROVIDER_DEFAULT).unwrap_err();
        assert_eq!(
            cursor_default,
            "model provider default is not allowed for cursor-agent; only composer-2.5 is permitted"
        );
    }

    // TC-1734 / FR-1725: precedence explicit > selected > config > runner > provider
    #[test]
    fn tc_1734_precedence_chain() {
        let cands = ModelCandidates {
            explicit: Some("opencode/beam-free"),
            selected: Some("opencode/glm-5.3-flash-free"),
            config_default: Some("opencode/step-5-preview-free"),
        };
        let r = ModelResolution::resolve("opencode", cands).unwrap();
        assert_eq!(r.source, ModelSource::Explicit);
        assert_eq!(r.model.as_deref(), Some("opencode/beam-free"));

        let cands = ModelCandidates {
            explicit: None,
            selected: Some("opencode/glm-5.3-flash-free"),
            config_default: Some("opencode/beam-free"),
        };
        let r = ModelResolution::resolve("opencode", cands).unwrap();
        assert_eq!(r.source, ModelSource::Selected);
        assert_eq!(r.model.as_deref(), Some("opencode/glm-5.3-flash-free"));

        let cands = ModelCandidates {
            explicit: None,
            selected: None,
            config_default: Some("opencode/beam-free"),
        };
        let r = ModelResolution::resolve("opencode", cands).unwrap();
        assert_eq!(r.source, ModelSource::ConfigDefault);
        assert_eq!(r.model.as_deref(), Some("opencode/beam-free"));

        let r = ModelResolution::resolve(
            "cursor",
            ModelCandidates {
                explicit: None,
                selected: None,
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::RunnerDefault);
        assert_eq!(r.model.as_deref(), Some("composer-2.5"));

        let r = ModelResolution::resolve(
            "agy",
            ModelCandidates {
                explicit: None,
                selected: None,
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::ProviderDefault);
        assert_eq!(r.model, None);
    }

    // TC-1735 / FR-1726: cursor fall-through and explicit error
    #[test]
    fn tc_1735_cursor_fallthrough_and_explicit_error() {
        let r = ModelResolution::resolve(
            "cursor",
            ModelCandidates {
                explicit: None,
                selected: Some("claude-x-fast"),
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::RunnerDefault);
        assert_eq!(r.model.as_deref(), Some("composer-2.5"));

        let r = ModelResolution::resolve(
            "cursor",
            ModelCandidates {
                explicit: None,
                selected: None,
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::RunnerDefault);
        assert_eq!(r.model.as_deref(), Some("composer-2.5"));

        assert!(
            ModelResolution::resolve(
                "cursor",
                ModelCandidates {
                    explicit: Some("gpt-5-fast"),
                    selected: None,
                    config_default: None,
                }
            )
            .is_err()
        );
    }

    // TC-1736 / FR-1732: agy flash-only and fast block
    #[test]
    fn tc_1736_agy_flash_and_fast_block() {
        let r = ModelResolution::resolve(
            "agy",
            ModelCandidates {
                explicit: Some("gemini-3.8-flash-high"),
                selected: None,
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::Explicit);
        assert_eq!(r.model.as_deref(), Some("gemini-3.8-flash-high"));

        let argon = ModelResolution::resolve(
            "agy",
            ModelCandidates {
                explicit: Some("gemini-4-argon-low"),
                selected: None,
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(argon.source, ModelSource::Explicit);
        assert_eq!(argon.model.as_deref(), Some("gemini-4-argon-low"));
        assert!(
            ModelResolution::resolve(
                "agy",
                ModelCandidates {
                    explicit: Some("gemini-4-argon-fast"),
                    selected: None,
                    config_default: None,
                }
            )
            .is_err()
        );

        let runners = ["cursor", "agy", "opencode", "grok", "codex"];
        for runner in runners {
            assert!(
                ModelResolution::resolve(
                    runner,
                    ModelCandidates {
                        explicit: Some("something-fast-here"),
                        selected: None,
                        config_default: None,
                    }
                )
                .is_err(),
                "{runner}"
            );
        }
    }

    // TC-1737 / FR-1725: config default and provider default label
    #[test]
    fn tc_1737_config_default_and_provider_label() {
        let r = ModelResolution::resolve(
            "opencode",
            ModelCandidates {
                explicit: None,
                selected: None,
                config_default: Some("opencode/beam-free"),
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::ConfigDefault);
        assert_eq!(r.model.as_deref(), Some("opencode/beam-free"));

        let r = ModelResolution::resolve(
            "agy",
            ModelCandidates {
                explicit: None,
                selected: None,
                config_default: None,
            },
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::ProviderDefault);
        assert_eq!(r.model, None);
        assert_eq!(r.label(), PROVIDER_DEFAULT);
    }

    // TC-1738 / FR-1729: catalog check no-catalog and listed
    #[test]
    fn tc_1738_catalog_no_catalog_and_listed() {
        assert!(matches!(
            check_catalog(None, None, None),
            CatalogCheck::NoCatalog
        ));
        assert!(matches!(
            check_catalog(Some("m"), None, None),
            CatalogCheck::NoCatalog
        ));
        assert!(matches!(
            check_catalog(Some("m"), Some(&[]), None),
            CatalogCheck::NoCatalog
        ));
        assert!(matches!(
            check_catalog(None, Some(&["a".to_string()]), None),
            CatalogCheck::NoCatalog
        ));

        let cat = vec![
            "opencode/beam-free".to_string(),
            "opencode/glm-5.3-flash-free".to_string(),
        ];
        match check_catalog(
            Some("opencode/beam-free"),
            Some(&cat),
            Some("opencode models"),
        ) {
            CatalogCheck::Listed => {}
            other => panic!("expected Listed, got {:?}", other),
        }
    }

    // TC-1739 / FR-1729: catalog check not-listed hint exact text
    #[test]
    fn tc_1739_catalog_not_listed_hint() {
        let cat = vec!["opencode/beam-free".to_string()];
        match check_catalog(
            Some("opencode/step-5-preview-free"),
            Some(&cat),
            Some("opencode models"),
        ) {
            CatalogCheck::NotListed { hint } => {
                assert_eq!(
                    hint,
                    "model opencode/step-5-preview-free is not offered by 'opencode models'; pick another model"
                );
            }
            other => panic!("expected NotListed, got {:?}", other),
        }
        match check_catalog(Some("opencode/step-5-preview-free"), Some(&cat), None) {
            CatalogCheck::NotListed { hint } => {
                assert_eq!(
                    hint,
                    "model opencode/step-5-preview-free is not offered by the runner's model list; pick another model"
                );
            }
            other => panic!("expected NotListed, got {:?}", other),
        }
    }

    // TC-2835 / FR-2834 + FR-3000: agy accepts open-model ids; fast and empty rejected
    #[test]
    fn tc_2835_agy_accepts_gemini_4_hydrogen() {
        for id in [
            "gemini-4-hydrogen",
            "gemini-4-hydrogen-low",
            "gemini-4-hydrogen-medium",
            "gemini-4-hydrogen-high",
            "gemini-4-hydrogen-xhigh",
            "GEMINI-4-HYDROGEN-HIGH",
            "gemini-4-argon",
            "gemini-4-argon-low",
            "gemini-4-pro",
            "claude-3-5-sonnet",
        ] {
            assert!(
                validate_model_for_runner("agy", id).is_ok(),
                "should accept {id}"
            );
        }
        assert!(validate_model_for_runner("agy", "gemini-3.8-flash-medium").is_ok());
        assert!(validate_model_for_runner("agy", "composer-2.5").is_ok());

        assert!(validate_model_for_runner("agy", "gemini-4-hydrogen-fast").is_err());
        assert!(validate_model_for_runner("agy", "gemini-3.8-flash-fast").is_err());
        assert_eq!(
            validate_model_for_runner("agy", "").unwrap_err(),
            "model id must not be empty"
        );
    }

    // TC-2836 / FR-2835: rejection messages reflect open agy policy; codex keeps composer-2.5
    #[test]
    fn tc_2836_agy_rejection_message_reflects_policy() {
        let fast_err = validate_model_for_runner("agy", "gemini-4-pro-fast").unwrap_err();
        assert_eq!(
            fast_err,
            "fast models are blocked by policy: gemini-4-pro-fast"
        );

        let grok_err = validate_model_for_runner("agy", "grok-4.7-high").unwrap_err();
        assert_eq!(
            grok_err,
            "model grok-4.7-high is not allowed for agy; only grok and cursor runners accept grok models"
        );

        let codex_err = validate_model_for_runner("codex", "x").unwrap_err();
        assert_eq!(
            codex_err,
            "model x is not allowed for codex; only composer-2.5 is permitted"
        );
    }

    // TC-3000 / FR-3000, FR-3001
    #[test]
    fn tc_3000_agy_and_cursor_accept_any_non_fast_model() {
        for id in [
            "gemini-4-carbon-high",
            "gemini-4-neon-xhigh",
            "gemini-4-argon-low",
            "gemini-pro-orchestrator",
            "claude-sonnet-5-5-high",
            "gpt-oss-120b-medium",
            "gemini-3.8-flash-low",
            "composer-2.5",
        ] {
            assert!(validate_model_for_runner("agy", id).is_ok(), "agy {id}");
        }
        for id in [
            "claude-sonnet-5-5-high",
            "grok-4.7-high",
            "gemini-4-carbon-high",
            "auto",
            "composer-2.5",
        ] {
            assert!(
                validate_model_for_runner("cursor", id).is_ok(),
                "cursor {id}"
            );
        }
        assert_eq!(
            validate_model_for_runner("agy", "").unwrap_err(),
            "model id must not be empty"
        );
        assert_eq!(
            validate_model_for_runner("cursor", "").unwrap_err(),
            "model id must not be empty"
        );
        assert!(validate_model_for_runner("agy", "grok-4.7-high").is_err());
    }

    // TC-3001 / FR-3002, FR-3003
    #[test]
    fn tc_3001_fast_blocked_unless_user_opt_in() {
        let fast_ids = [
            "composer-2.5-fast",
            "grok-4.7-build-fast",
            "gemini-3-flash-fast",
            "opencode/glm-fast-free",
        ];
        let runners = ["cursor", "agy", "opencode", "grok", "codex"];
        for runner in runners {
            for id in fast_ids {
                let err = validate_model_for_runner_with(runner, id, false).unwrap_err();
                assert!(
                    err.contains("fast models are blocked by policy"),
                    "{runner} {id}: {err}"
                );
            }
        }
        assert!(validate_model_for_runner_with("cursor", "composer-2.5-fast", true).is_ok());
        assert!(validate_model_for_runner_with("agy", "gemini-4-carbon-fast", true).is_ok());
        assert!(validate_model_for_runner_with("codex", "composer-2.5-fast", true).is_err());
        assert!(
            validate_model_for_runner_with("opencode", "opencode/glm-fast-free", true).is_err()
        );
        assert!(validate_model_for_runner_with("grok", "grok-4.7-build-fast", true).is_err());
        assert!(!allow_fast());
    }
}
