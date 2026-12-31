//! The Builder prompt: method, hard rules, stack recipe and delivery criteria.
//!
//! The method/evidence structure, hard scope rules and per-recipe criteria are adapted from
//! Craft Anything v0.6.1 (`crates/ai/src/rebuild/brief.rs`, `stacks.toml` and `self_check.rs`,
//! dual licensed MIT OR Apache-2.0). The
//! wording is ADA's own and no code was copied.
use std::path::{Path, PathBuf};

use super::recipe::{Recipe, SPEC_VERIFICATION};
use super::StartInput;

fn read_doc(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// The project's or workspace's `docs/spec.md` and `docs/adr/*.md`, when they exist. The project
/// folder (the parent of `.ada/builder`) wins over the workspace copy.
fn project_docs(workspace: &Path) -> Vec<(String, String)> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(ada) = workspace.parent() {
        if ada.file_name().and_then(|name| name.to_str()) == Some(".ada") {
            if let Some(root) = ada.parent() {
                roots.push(root.to_path_buf());
            }
        }
    }
    if !roots.iter().any(|root| root == workspace) {
        roots.push(workspace.to_path_buf());
    }
    for root in roots {
        let docs = root.join("docs");
        let mut found = Vec::new();
        if let Some(spec) = read_doc(&docs.join("spec.md")) {
            found.push(("docs/spec.md".to_owned(), spec));
        }
        let adr_dir = docs.join("adr");
        if let Ok(entries) = std::fs::read_dir(&adr_dir) {
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension().and_then(|ext| ext.to_str()) == Some("md")
                        && path.is_file()
                })
                .collect();
            files.sort();
            for file in files {
                if let Some(content) = read_doc(&file) {
                    let name = file
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("adr.md");
                    found.push((format!("docs/adr/{name}"), content));
                }
            }
        }
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

pub fn build_prompt(
    input: &StartInput,
    target: &str,
    workspace: &Path,
    existing: bool,
    recipe: Recipe,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    let docs = project_docs(workspace);
    let plan = env.script_plan();
    let mut prompt = String::new();
    prompt.push_str(
        "You are ADA's Builder. Create or update the requested result inside the Builder \
         workspace only.\n\n",
    );
    prompt.push_str("## Runtime environment (detected)\n");
    prompt.push_str(&env.environment_block());
    prompt.push_str("\n\n");

    prompt.push_str("## Method: evidence and verification\n");
    let verify_command = if plan.available {
        format!(
            "`{}` (detected shell: {})",
            plan.verify.command,
            env.shell()
                .map(|shell| shell.program.display().to_string())
                .unwrap_or_else(|| "not detected".into())
        )
    } else {
        "no executable shell was detected in the runtime environment, so the verification \
         script cannot be executed; use the available native checks and declare that limitation \
         under unknowns instead of promising a shell"
            .to_owned()
    };
    prompt.push_str(&format!(
        "1. Read the request, `docs/spec.md` and `docs/adr/*.md` when they exist, and the \
         current workspace state before changing anything; list the concrete requirements and \
         acceptance criteria.\n\
         2. Plan the smallest complete change that satisfies every requirement; the request \
         wins over the stack recipe when they differ.\n\
         3. Build the result and keep all source, assets, manifests and dependencies inside \
         the workspace.\n\
         4. Verify with real commands: build, tests and a local smoke check. Inspect their \
         output instead of assuming success.\n\
         5. Cite evidence for every claim: the exact file path, command or output that supports \
         it. Mark estimates and unverified items as unknowns; absence of evidence is not proof.\n\
         6. Run {verify_command} before finishing and make every required check pass. Fix \
         failures instead of hiding them.\n\
         7. If something cannot be verified, report it under unknowns instead of claiming \
         success.\n\n"
    ));

    prompt.push_str("## Hard rules\n");
    let sandbox_rule = if env.runtime.sandbox.available {
        format!(
            "Builder checks run inside {} with no external network access and an empty HOME; install or vendor dependencies inside the workspace.",
            crate::prompt_env::sandbox_text(env)
        )
    } else {
        format!(
            "No sandbox backend is available here ({}); confined Builder checks cannot run, so declare any unexecuted check under unknowns instead of claiming success.",
            crate::prompt_env::sandbox_text(env)
        )
    };
    prompt.push_str(&format!(
        "- Write only inside the workspace: {}. Do not modify files outside it.\n\
         - Do not leave dev servers, watchers, daemons or background processes running. Any \
         server started by a script must be stopped before the script exits.\n\
         - Do not omit or silently weaken requirements; if a requirement cannot be met, state \
         it under unknowns with the exact reason.\n\
         - Do not run interactive commands or wait for user input.\n\
         - {sandbox_rule}\n\
         - Keep the final summary brief: what was produced, the exact runnable output path, \
         the commands run with their results, and any unknowns. Do not paste code.\n\n",
        workspace.display()
    ));

    prompt.push_str("## Project spec and ADR\n");
    if docs.is_empty() {
        prompt.push_str(
            "Check for docs/spec.md and docs/adr/*.md in the project before changing anything; \
             when they exist their requirements and acceptance criteria are binding. Verify \
             every acceptance criterion against them with a real command and cite the exact \
             evidence; report anything you cannot verify under unknowns.\n\n",
        );
    } else {
        prompt.push_str(
            "These project documents are binding alongside the request: take their requirements \
             and acceptance criteria and verify each one with a real command and exact evidence; \
             anything you cannot verify goes under unknowns.\n",
        );
        for (path, content) in &docs {
            prompt.push_str(&format!("\n### {path}\n{content}\n"));
        }
        prompt.push('\n');
    }

    prompt.push_str(&format!("Workspace: {}\n", workspace.display()));
    prompt.push_str(&format!("Target: {target}\n"));
    prompt.push_str(&format!("Mode: {}\n", input.mode.as_str()));
    if let Some(stack) = &input.build_with {
        prompt.push_str(&format!("Stack: {stack}\n"));
    }
    if let Some(rounds) = input.rounds {
        prompt.push_str(&format!(
            "Rounds: {rounds} (extra refinement rounds after the first pass)\n"
        ));
    }
    prompt.push_str(&format!(
        "Generate assets: {}\n",
        if input.generate_assets { "yes" } else { "no" }
    ));
    if existing {
        prompt.push_str("Continuation: the workspace already contains output from an earlier \
                         build. ");
        if input.resume {
            prompt.push_str("Continue that build, preserving what is useful.\n");
        } else {
            prompt.push_str("Use the existing files as the starting point and update them.\n");
        }
    } else {
        prompt.push_str("Continuation: this is a new build; the workspace is empty.\n");
    }

    prompt.push_str(&format!("\n## Stack recipe: {}\n", recipe.token()));
    prompt.push_str(&recipe.prompt(env));
    prompt.push('\n');
    prompt.push_str(SPEC_VERIFICATION);
    prompt.push('\n');

    prompt.push_str("\n## Acceptance criteria and deliverables\n");
    match recipe {
        Recipe::Web => {
            prompt.push_str("- index.html exists at the workspace root and the site's source files exist.\n");
        }
        Recipe::Desktop => {
            prompt.push_str("- The native app source files and the build artifact exist inside the workspace.\n");
        }
        Recipe::Game2d => {
            prompt.push_str("- level.json and its assets exist inside the workspace.\n");
            if env.runtime.game_assets.local_ready() {
                prompt.push_str(
                    "- Any local asset output stays inside the workspace under `media/generated/` \
                     with provenance sidecars under `.ada/media/`; `.blend` export or conversion \
                     goes through the sandboxed Sculta flow with the detected Blender, and Craft \
                     `generateAssets` is a paid/cloud path, never local.\n",
                );
            }
        }
        Recipe::Api => {
            prompt.push_str("- The service source files and manifests exist inside the workspace.\n");
        }
        Recipe::Video => {
            prompt.push_str("- scene.html and the assets it references exist inside the workspace.\n");
        }
        Recipe::Generic => {
            prompt.push_str("- The requested source files and runnable output exist inside the workspace.\n");
        }
    }
    if plan.available {
        prompt.push_str(&format!(
            "- `{}` exists, exits 0, performs the build and a smoke check, and leaves no \
             process running.\n\
             - `{}` exists and exits 0 when automated tests apply; when it is absent the \
             checks record an unknown and tests are not claimed as run.\n",
            plan.verify_name(),
            plan.tests_name()
        ));
    } else {
        prompt.push_str(&format!(
            "- No executable shell was detected, so `{}` and `{}` cannot run here; use the \
             available native checks and record every unexecuted check as unknown.\n",
            plan.verify_name(),
            plan.tests_name()
        ));
    }
    if env.runtime.sandbox.available {
        prompt.push_str(
            "- Dependencies needed by the build are installed or vendored inside the workspace; the verification sandbox is offline with an empty HOME.\n",
        );
    } else {
        prompt.push_str(
            "- Confined verification is unavailable without a sandbox backend; install or vendor dependencies inside the workspace and declare unrun checks under unknowns.\n",
        );
    }
    prompt.push_str(
        "- Print structured result lines when useful: `ADA_CLAIM|1|id|text|expected=...|actual=...` \
         (use 0 for a failing claim), `ADA_UNKNOWN|id|text|value=...` and \
         `ADA_SKIP|id|reason` for checks that did not run.\n\n",
    );

    prompt.push_str("Request:\n");
    if input.request.is_empty() {
        prompt.push_str("Continue the existing build.\n");
    } else {
        prompt.push_str(&input.request);
        prompt.push('\n');
    }
    prompt.push_str(
        "\nWrite every file only inside the workspace above and do not modify files outside it. \
         Keep the final summary brief: what was produced, where the runnable output is, the \
         commands run and their results, and any unknowns.\n",
    );
    prompt
}
