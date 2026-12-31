//! Immutable checkouts protect the sources used for tests and release artifacts.

#[test]
fn checkout_steps_share_one_immutable_release() {
    let mut pins = Vec::new();
    for file in ["ci.yml", "release.yml", "wiki.yml"] {
        let workflow = std::fs::read_to_string(crate::root().join(".github/workflows").join(file)).unwrap();
        for line in workflow.lines() {
            if let Some((_, version)) = line.split_once("uses: actions/checkout@") {
                let pin = version.split_whitespace().next().unwrap();
                assert_eq!(pin.len(), 40, "{file}: checkout must use a full commit SHA");
                assert!(pin.bytes().all(|b| b.is_ascii_hexdigit()));
                pins.push(pin.to_string());
            }
        }
    }
    assert!(!pins.is_empty());
    assert!(pins.iter().all(|pin| pin == &pins[0]));
}

fn no_token(environment: &serde_yaml_ng::Value) -> bool {
    ["GH_TOKEN", "GITHUB_TOKEN"].iter().all(|key| environment.get(*key).is_none())
}

fn credentials_are_scoped(workflow: &serde_yaml_ng::Value) -> Result<(), String> {
    if !no_token(&workflow["env"]) { return Err("workflow environment exposes a git token".into()); }
    let jobs = workflow["jobs"].as_mapping().ok_or("workflow has no jobs")?;
    let version = &workflow["jobs"]["version"];
    if !no_token(&version["env"]) { return Err("version environment exposes a git token".into()); }
    for job in jobs.values() {
        let steps = job["steps"].as_sequence().ok_or("job has no steps")?;
        for step in steps {
            if step["uses"].as_str().is_some_and(|name| name.starts_with("actions/checkout@")) {
                let input = &step["with"]["persist-credentials"];
                if input.as_bool() != Some(false) && input.as_str() != Some("false") {
                    return Err("checkout must explicitly disable credential persistence".into());
                }
            }
            let run = step["run"].as_str().unwrap_or_default();
            if job == version && run.contains("cargo ") && !no_token(&step["env"]) {
                return Err("version build command exposes a git token".into());
            }
            if run.contains(" push ") {
                if !run.contains("credential.helper=!gh auth git-credential") { return Err("push requires command-scoped credentials".into()); }
                if run.contains("${{ github.ref_name }}") { return Err("branch names must enter the shell through an environment variable".into()); }
            }
        }
    }
    Ok(())
}

#[test]
fn release_build_commands_do_not_inherit_write_credentials() {
    let workflow = std::fs::read_to_string(crate::root().join(".github/workflows/release.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
    credentials_are_scoped(&workflow).unwrap();
}

#[test]
fn workflow_credentials_checks_reject_comments_and_inherited_tokens() {
    let source = r#"
jobs:
  version:
    steps:
      - uses: actions/checkout@fixture
        with:
          persist-credentials: false
      - run: cargo xtask bump --commit --tag
      - env:
          GH_TOKEN: fixture-token
          REF_NAME: fixture-branch
        run: git -c 'credential.helper=!gh auth git-credential' push origin "HEAD:${REF_NAME}"
"#;
    let parse = |source: &str| serde_yaml_ng::from_str(source).unwrap();
    assert!(credentials_are_scoped(&parse(source)).is_ok());
    for input in ["true # persist-credentials: false", "'true'", "null", "'${{ inputs.persist }}'"] {
        assert!(credentials_are_scoped(&parse(&source.replace("persist-credentials: false", &format!("persist-credentials: {input}")))).is_err(), "{input}");
    }
    for source in [format!("env:\n  GH_TOKEN: fixture-token\n{source}"), source.replace("  version:\n", "  version:\n    env:\n      GH_TOKEN: fixture-token\n"), source.replace("      - run: cargo", "      - env:\n          GH_TOKEN: fixture-token\n        run: cargo")] {
        assert!(credentials_are_scoped(&parse(&source)).is_err());
    }
}

/// Build artifacts must come from completed producer jobs and pass the
/// downloader's digest check before the publish job signs their contents.
fn release_artifact_handoff(workflow: &serde_yaml_ng::Value) -> Result<(), String> {
    let jobs = workflow["jobs"].as_mapping().ok_or("workflow has no jobs")?;
    let publish = &workflow["jobs"]["publish"];
    if !publish["if"].is_null() && !matches!(publish["if"].as_str(), Some("success()" | "${{ success() }}")) {
        return Err("publication must require successful artifact producers".into());
    }
    let needs = publish["needs"].as_sequence().ok_or("publish has no producer dependencies")?;
    for (id, job) in jobs {
        let produces = job["steps"].as_sequence().ok_or("job has no steps")?.iter().any(|step| {
            step["uses"].as_str().is_some_and(|name| name.starts_with("actions/upload-artifact@"))
                && step["with"]["name"].as_str().is_some_and(|name| name.starts_with("dist-"))
        });
        if produces && !needs.contains(id) { return Err("publish does not wait for an artifact producer".into()); }
    }
    let downloads: Vec<_> = publish["steps"].as_sequence().ok_or("publish has no steps")?.iter().filter(|step| {
        step["uses"].as_str().is_some_and(|name| name.starts_with("actions/download-artifact@"))
    }).collect();
    if downloads.len() != 1 { return Err("publish requires one distribution download".into()); }
    let download = downloads[0];
    if !download["if"].is_null() {
        return Err("distribution downloads must not be conditional".into());
    }
    if download["uses"].as_str() != Some("actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333") {
        return Err("distribution downloads must use the reviewed immutable action".into());
    }
    let input = &download["with"];
    let enabled = |value: &serde_yaml_ng::Value| value.as_bool() == Some(true) || value.as_str() == Some("true");
    if input["pattern"].as_str() != Some("dist-*") || input["path"].as_str() != Some("dist") || !enabled(&input["merge-multiple"]) {
        return Err("publish must merge every distribution artifact into dist".into());
    }
    if !input["digest-mismatch"].is_null() && input["digest-mismatch"].as_str() != Some("error") {
        return Err("artifact digest mismatches must fail publication".into());
    }
    let disabled = |value: &serde_yaml_ng::Value| value.is_null() || value.as_bool() == Some(false) || value.as_str() == Some("false");
    if !disabled(&input["skip-decompress"]) || !disabled(&download["continue-on-error"]) {
        return Err("publication must receive extracted, verified artifacts".into());
    }
    for key in ["name", "artifact-ids", "repository", "run-id", "github-token"] {
        if !input[key].is_null() { return Err("distribution artifacts must come from this workflow run".into()); }
    }
    Ok(())
}

/// The production handoff stays pinned, waits for all architectures and fails
/// closed when its input selection or integrity policy is weakened.
#[test]
fn release_artifact_downloads_keep_producer_and_integrity_contracts() {
    let source = std::fs::read_to_string(crate::root().join(".github/workflows/release.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&source).unwrap();
    release_artifact_handoff(&workflow).unwrap();
    for (key, value) in [
        ("pattern", "other-*"), ("path", "elsewhere"), ("merge-multiple", "false"),
        ("digest-mismatch", "warn"), ("digest-mismatch", "ignore"),
        ("skip-decompress", "true"), ("name", "dist-one-target"), ("run-id", "123"),
    ] {
        let mut invalid = workflow.clone();
        let step = invalid["jobs"]["publish"]["steps"].as_sequence_mut().unwrap().iter_mut().find(|step| {
            step["uses"].as_str().is_some_and(|name| name.starts_with("actions/download-artifact@"))
        }).unwrap();
        step["with"][key] = serde_yaml_ng::Value::String(value.into());
        assert!(release_artifact_handoff(&invalid).is_err(), "{key}={value}");
    }
    let mut old = workflow.clone();
    let step = old["jobs"]["publish"]["steps"].as_sequence_mut().unwrap().iter_mut().find(|step| {
        step["uses"].as_str().is_some_and(|name| name.starts_with("actions/download-artifact@"))
    }).unwrap();
    step["uses"] = serde_yaml_ng::Value::String("actions/download-artifact@v4".into());
    assert!(release_artifact_handoff(&old).is_err());
    let mut early = workflow.clone();
    early["jobs"]["publish"]["needs"].as_sequence_mut().unwrap().retain(|job| job.as_str() != Some("build-musl"));
    assert!(release_artifact_handoff(&early).is_err());

    for (scope, key, value) in [
        ("step", "if", "${{ inputs.rebuild }}"),
        ("with", "skip-decompress", "${{ true }}"),
        ("step", "continue-on-error", "${{ true }}"),
    ] {
        let mut invalid = workflow.clone();
        let download = invalid["jobs"]["publish"]["steps"].as_sequence_mut().unwrap().iter_mut().find(|step| {
            step["uses"].as_str().is_some_and(|name| name.starts_with("actions/download-artifact@"))
        }).unwrap();
        if scope == "with" { download["with"][key] = serde_yaml_ng::Value::String(value.into()); }
        else { download[key] = serde_yaml_ng::Value::String(value.into()); }
        assert!(release_artifact_handoff(&invalid).is_err(), "{key}={value}");
    }
    for condition in ["always()", "${{ always() }}", "failure()", "${{ !cancelled() }}", "needs.build.result == 'success' || needs.build-musl.result == 'skipped'"] {
        let mut invalid = workflow.clone();
        invalid["jobs"]["publish"]["if"] = serde_yaml_ng::Value::String(condition.into());
        assert!(release_artifact_handoff(&invalid).is_err(), "{condition}");
    }
    for condition in ["success()", "${{ success() }}"] {
        let mut safe = workflow.clone();
        safe["jobs"]["publish"]["if"] = serde_yaml_ng::Value::String(condition.into());
        release_artifact_handoff(&safe).unwrap();
    }
    let mut safe = workflow;
    let download = safe["jobs"]["publish"]["steps"].as_sequence_mut().unwrap().iter_mut().find(|step| {
        step["uses"].as_str().is_some_and(|name| name.starts_with("actions/download-artifact@"))
    }).unwrap();
    download["with"]["skip-decompress"] = serde_yaml_ng::Value::Bool(false);
    download["continue-on-error"] = serde_yaml_ng::Value::String("false".into());
    release_artifact_handoff(&safe).unwrap();
}

#[test]
fn nix_runner_memory_is_prepared_before_compilation_without_reducing_release_optimization() {
    let workflow = std::fs::read_to_string(crate::root().join(".github/workflows/ci.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
    let steps = workflow["jobs"]["nix"]["steps"].as_sequence().unwrap();
    let memory = steps.iter().position(|step| step["uses"].as_str() == Some("./.github/actions/lto-swap")).unwrap();
    assert_eq!(steps[memory]["with"]["max-gb"].as_str(), Some("32"));
    assert_eq!(steps[memory]["with"]["keep-free-gb"].as_str(), Some("24"));
    assert_eq!(steps[memory]["with"]["min-gb"].as_str(), Some("16"));
    let action = std::fs::read_to_string(crate::root().join(".github/actions/lto-swap/action.yml")).unwrap();
    assert!(action.contains("cannot prepare required build swap\"\n          exit 1"), "insufficient disk must stop the build before linking without swap");
    for (index, step) in steps.iter().enumerate() {
        let run = step["run"].as_str().unwrap_or_default();
        if run.contains("nix build") || run.contains("nix flake check") {
            assert!(memory < index, "swap must exist before the evaluator starts builders");
            assert!(run.contains("--max-jobs 1 --cores 1"), "leave runner headroom with one derivation and compiler job");
        }
    }
    let manifest: toml::Value = toml::from_str(&std::fs::read_to_string(crate::root().join("Cargo.toml")).unwrap()).unwrap();
    assert_eq!(manifest["profile"]["release"]["lto"].as_str(), Some("fat"));
    assert_eq!(manifest["profile"]["release"]["codegen-units"].as_integer(), Some(1));
}

/// A fat-LTO link that takes the whole machine cuts GitHub's agent off, and
/// the release fails without a log.
#[test]
fn every_release_build_leaves_the_runner_memory_of_its_own() {
    let action = std::fs::read_to_string(crate::root().join(".github/actions/lto-swap/action.yml")).unwrap();
    for exported in ["LTO_MEMORY=$limit", "LTO_CGROUP=$cgroup"] {
        assert!(action.contains(exported), "{exported}");
    }
    let workflow = std::fs::read_to_string(crate::root().join(".github/workflows/release.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
    for (job, limit) in [
        ("build", "\"$LTO_CGROUP/cgroup.procs\""),
        ("build-freebsd", "\"$LTO_CGROUP/cgroup.procs\""),
        ("build-musl", "--memory \"$LTO_MEMORY\" --memory-swap -1"),
    ] {
        let steps = workflow["jobs"][job]["steps"].as_sequence().unwrap();
        let memory = steps.iter().position(|step| step["uses"].as_str() == Some("./.github/actions/lto-swap")).unwrap();
        let (at, run) = steps
            .iter()
            .enumerate()
            .find_map(|(i, step)| step["run"].as_str().filter(|run| run.contains("-- build --target")).map(|run| (i, run)))
            .unwrap();
        assert!(memory < at, "{job}: the limit exists before the build");
        assert!(run.find(limit).unwrap() < run.find("-- build --target").unwrap(), "{job}: the build runs within it");
    }
}

fn nix_build_boundary(workflow: &serde_yaml_ng::Value, job: &str) -> Result<(), &'static str> {
    let steps = workflow["jobs"][job]["steps"].as_sequence().ok_or("missing Nix steps")?;
    let install = steps.iter().position(|step| step["uses"].as_str().is_some_and(|name| name.starts_with("cachix/install-nix-action@"))).ok_or("missing Nix installer")?;
    let budget = steps.iter().position(|step| step["uses"].as_str() == Some("./.github/actions/nix-build-limits")).ok_or("missing daemon limits")?;
    if install >= budget || steps[budget].get("if").is_some() || steps[budget].get("continue-on-error").is_some() {
        return Err("daemon limits must be installed unconditionally after Nix");
    }
    for (index, step) in steps.iter().enumerate() {
        if step["run"].as_str().is_some_and(|run| run.contains("nix eval") || run.contains("nix build") || run.contains("nix flake check")) && index <= budget {
            return Err("Nix starts before its memory boundary");
        }
    }
    let diagnostics = steps.iter().find(|step| step["name"].as_str() == Some("Build resource diagnostics")).ok_or("missing diagnostics")?;
    if diagnostics["if"].as_str() != Some("always()") {
        return Err("failed builds must retain diagnostics");
    }
    if diagnostics["run"].as_str().map(str::trim) != Some("cargo run --locked --quiet --package xtask -- nix-runner report")
        || diagnostics["env"]["CACHIX_AUTH_TOKEN"].as_str() != Some("") {
        return Err("Rust diagnostics must run without cache credentials");
    }
    Ok(())
}

#[test]
fn nix_checks_and_cache_contain_builders_and_preserve_failure_diagnostics() {
    let cargo: toml::Value = toml::from_str(&std::fs::read_to_string(crate::root().join(".cargo/config.toml")).unwrap()).unwrap();
    assert_eq!(cargo["net"]["git-fetch-with-cli"].as_bool(), Some(true), "fresh Nix bootstrap and failure diagnostics must fetch pinned Git sources through the system Git client");
    let ci: serde_yaml_ng::Value = serde_yaml_ng::from_str(&std::fs::read_to_string(crate::root().join(".github/workflows/ci.yml")).unwrap()).unwrap();
    let checker = ci["jobs"]["compositor-checkers"]["steps"].as_sequence().unwrap().iter().find_map(|step| step["run"].as_str()).unwrap();
    let packages = checker.lines().find(|line| line.contains("pacman -Syu")).unwrap();
    assert!(packages.split_whitespace().any(|package| package == "git"), "the private checker container must provide Cargo's Git transport");
    let action = std::fs::read_to_string(crate::root().join(".github/actions/nix-build-limits/action.yml")).unwrap();
    let action: serde_yaml_ng::Value = serde_yaml_ng::from_str(&action).unwrap();
    let setup = &action["runs"]["steps"][1];
    assert!(action["runs"]["steps"][0]["uses"].as_str().unwrap().starts_with("dtolnay/rust-toolchain@"));
    assert_eq!(action["runs"]["steps"][0]["with"]["toolchain"].as_str(), Some("stable"));
    assert_eq!(setup["run"].as_str().unwrap().trim(), "cargo run --locked --quiet --package xtask -- nix-runner prepare");
    assert_eq!(setup["env"]["CACHIX_AUTH_TOKEN"].as_str(), Some(""));
    for (file, job) in [("ci.yml", "nix"), ("nix-cache.yml", "cache"), ("nix-cache.yml", "cache-main")] {
        let workflow = std::fs::read_to_string(crate::root().join(".github/workflows").join(file)).unwrap();
        let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
        nix_build_boundary(&workflow, job).unwrap();
        for key in ["if", "continue-on-error"] {
            let mut unsafe_workflow = workflow.clone();
            let steps = unsafe_workflow["jobs"][job]["steps"].as_sequence_mut().unwrap();
            let budget = steps.iter_mut().find(|step| step["uses"].as_str() == Some("./.github/actions/nix-build-limits")).unwrap();
            budget[key] = serde_yaml_ng::Value::Bool(true);
            assert!(nix_build_boundary(&unsafe_workflow, job).is_err(), "{file}: {key}");
        }
        let mut early_build = workflow.clone();
        let steps = early_build["jobs"][job]["steps"].as_sequence_mut().unwrap();
        let budget = steps.iter().position(|step| step["uses"].as_str() == Some("./.github/actions/nix-build-limits")).unwrap();
        let build = steps.iter().position(|step| step["name"].as_str() == Some("Build")).unwrap();
        steps.swap(budget, build);
        assert!(nix_build_boundary(&early_build, job).is_err());
    }
}

/// Released versions must be downloadable: the package can't depend on the
/// commit it is built from, a version's tag is cached before main, a build in
/// progress is never cancelled, and `nix-cached` moves only after all of them.
#[test]
fn every_release_reaches_the_nix_cache() {
    let read = |path: &str| std::fs::read_to_string(crate::root().join(path)).unwrap();
    let flake = read("flake.nix");
    for commit in ["self.rev", "self.dirtyRev", "self.lastModified", "inherit (self) lastModified"] {
        assert!(!flake.contains(commit), "flake.nix: `{commit}` would give every commit its own build");
    }
    let sources = flake.split("fileset = lib.fileset.unions [").nth(1).and_then(|rest| rest.split(']').next()).expect("the package lists what it reads");
    let sources: Vec<&str> = sources.split_whitespace().collect();
    for path in sources.iter().filter(|path| path.starts_with("./")) {
        assert!(crate::root().join(path).exists(), "flake.nix: {path} doesn't exist");
    }
    for unread in ["./.", "./docs", "./README.md", "./index.html", "./packaging", "./packaging/aur"] {
        assert!(!sources.contains(&unread), "flake.nix: {unread} changes between releases without changing Mandara");
    }
    assert!(flake.contains("(lib.fileset.difference ./assets websiteAssets)"), "the website's own files don't change Mandara");

    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&read(".github/workflows/nix-cache.yml")).unwrap();
    assert_eq!(workflow["concurrency"]["cancel-in-progress"].as_bool(), Some(false), "releases follow each other faster than a build takes");
    let (release, main) = (&workflow["jobs"]["cache"], &workflow["jobs"]["cache-main"]);
    assert_eq!(release["env"]["COMMIT"].as_str(), Some("${{ needs.commits.outputs.release }}"));
    assert_eq!(main["env"]["COMMIT"].as_str(), Some("${{ needs.commits.outputs.main }}"));
    for part in ["steps", "strategy"] {
        assert!(!release[part].is_null() && release[part] == main[part], "main is cached exactly as a version is: {part}");
    }
    assert!(main["needs"].as_sequence().unwrap().iter().any(|job| job.as_str() == Some("cache")), "the version comes first");
    let ready = &workflow["jobs"]["ready"];
    let needs: Vec<_> = ready["needs"].as_sequence().unwrap().iter().filter_map(|job| job.as_str()).collect();
    assert_eq!(needs, ["commits", "cache"], "nix-cached moves once every channel has the version, whatever happens to main");
    assert!(ready["if"].is_null(), "a failed channel must leave nix-cached where it is");
    assert_eq!(ready["permissions"]["contents"].as_str(), Some("write"));
    let moves = ready["steps"].as_sequence().unwrap().iter().find_map(|step| step["run"].as_str().filter(|run| run.contains("git push"))).expect("a step moves the branch");
    let (stripped, committed) = (moves.find("git rm -rq --cached .github"), moves.find("git commit-tree"));
    assert!(stripped.is_some() && stripped < committed, "GitHub's token can't publish workflow files that differ from main's");
    assert!(!sources.iter().any(|path| path.starts_with("./.github")), "nix-cached has no .github");
    assert!(!moves.contains("--force") && !moves.contains("+$commit"), "nix-cached only moves forward");
    assert_eq!(workflow["permissions"]["contents"].as_str(), Some("read"), "only the job that moves the branch may write");
    assert!(read("docs/install.md").contains("github:theHamdiz/mandara/nix-cached"));
}

/// Runs the workflow's own step against a throwaway repository: the branch
/// takes each newer version, without `.github`, and stays when an older
/// version's job is run again.
#[cfg(target_os = "linux")]
#[test]
fn the_nix_branch_never_goes_back_to_an_older_version() {
    let workflow = std::fs::read_to_string(crate::root().join(".github/workflows/nix-cache.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
    let steps = workflow["jobs"]["ready"]["steps"].as_sequence().unwrap();
    let script = steps.iter().find_map(|step| step["run"].as_str().filter(|run| run.contains("git push"))).expect("a step moves the branch");

    let dir = std::env::temp_dir().join(format!("mandara-nix-branch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let work = dir.join("work");
    std::fs::create_dir_all(work.join(".github")).unwrap();
    let run = |program: &str, args: &[&str], tag: &str| {
        let mut command = std::process::Command::new(program);
        // A Git hook's own variables would point this at the real repository.
        for (key, _) in std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_")) {
            command.env_remove(key);
        }
        let out = command
            .args(args)
            .current_dir(&work)
            .env("TAG", tag)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs(["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"].map(|key| (key, "Test")))
            .envs(["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"].map(|key| (key, "test@example.com")))
            .output()
            .unwrap();
        assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let git = |args: &[&str]| run("git", args, "");
    let remote = dir.join("remote.git");
    let remote = remote.to_str().unwrap();
    git(&["init", "-q", "--bare", remote]);
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", remote]);
    for version in ["v0.72.2", "v0.72.10"] {
        std::fs::write(work.join("version"), version).unwrap();
        std::fs::write(work.join(".github/ci.yml"), version).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", version]);
        git(&["tag", version]);
    }
    let publish = |tag: &str| {
        git(&["checkout", "-qf", tag]);
        run("bash", &["-e", "-o", "pipefail", "-c", script], tag);
        (git(&["--git-dir", remote, "show", "nix-cached:version"]), git(&["--git-dir", remote, "rev-list", "--count", "nix-cached"]))
    };
    let at = |version: &str, commits: &str| (version.to_owned(), commits.to_owned());
    assert_eq!(publish("v0.72.2"), at("v0.72.2", "1"));
    assert_eq!(publish("v0.72.10"), at("v0.72.10", "2"), "a newer version moves the branch");
    assert_eq!(publish("v0.72.2"), at("v0.72.10", "2"), "an older one run again leaves it");
    assert_eq!(publish("v0.72.10"), at("v0.72.10", "2"), "nor does the same one add a commit");
    assert_eq!(git(&["--git-dir", remote, "ls-tree", "--name-only", "nix-cached"]), "version", "without .github");

    // A branch that points right at a version's own commit counts too.
    git(&["checkout", "-qf", "v0.72.10"]);
    git(&["commit", "-q", "--allow-empty", "-m", "chore(release): mandara v0.72.10", "-m", "mandara-app 0.72.10"]);
    git(&["push", "-qf", "origin", "HEAD:refs/heads/nix-cached"]);
    let tip = git(&["--git-dir", remote, "rev-parse", "nix-cached"]);
    for again in ["v0.72.2", "v0.72.10"] {
        publish(again);
        assert_eq!(git(&["--git-dir", remote, "rev-parse", "nix-cached"]), tip, "{again}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The Nix jobs GitHub starts for `event`: the `(channel, archive)` pairs of
/// the matrix's `include`, which is either a plain list or one
/// `fromJSON(github.event_name == 'pull_request' && '<json>' || '<json>')`.
fn nix_jobs(matrix: &serde_yaml_ng::Value, event: &str) -> Vec<(String, String)> {
    let pairs = |entries: &[serde_json::Value]| -> Vec<(String, String)> {
        entries
            .iter()
            .map(|entry| (entry["channel"].as_str().unwrap().to_owned(), entry["archive"].as_str().unwrap().to_owned()))
            .collect()
    };
    if let Some(list) = matrix["include"].as_sequence() {
        let json: Vec<serde_json::Value> = list.iter().map(|entry| serde_json::to_value(entry).unwrap()).collect();
        return pairs(&json);
    }
    let expression = matrix["include"].as_str().expect("matrix include is a list or one expression");
    let inner = expression
        .trim()
        .strip_prefix("${{ fromJSON(github.event_name == 'pull_request' && '")
        .and_then(|rest| rest.strip_suffix("') }}"))
        .expect("the include chooses its list by whether the event is a pull request");
    let (when_pr, otherwise) = inner.split_once("' || '").expect("one list for pull requests, one for everything else");
    let chosen = if event == "pull_request" { when_pr } else { otherwise };
    let list: Vec<serde_json::Value> = serde_json::from_str(chosen).unwrap();
    pairs(&list)
}

#[test]
fn nix_builds_cover_stable_unstable_and_the_previous_reported_release() {
    let workflow = std::fs::read_to_string(crate::root().join(".github/workflows/ci.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
    let job = &workflow["jobs"]["nix"];
    let matrix = &job["strategy"]["matrix"];
    assert!(
        matrix["exclude"].is_null() && matrix["channel"].is_null(),
        "with an `include` beside a base matrix or an `exclude`, GitHub adds back every include entry no job matches"
    );
    // Pull requests build the stable channel only; main and manual runs build all three.
    let stable = vec![("nixos-26.05".to_owned(), "tar.zst".to_owned())];
    let every = vec![
        ("nixos-26.05".to_owned(), "tar.zst".to_owned()),
        ("nixos-unstable".to_owned(), "tar.zst".to_owned()),
        ("nixos-25.11".to_owned(), "tar.xz".to_owned()),
    ];
    assert_eq!(nix_jobs(matrix, "pull_request"), stable);
    assert_eq!(nix_jobs(matrix, "push"), every);
    assert_eq!(nix_jobs(matrix, "workflow_dispatch"), every);
    for step in job["steps"].as_sequence().unwrap() {
        if let Some(run) = step["run"].as_str()
            && (run.contains("nix build") || run.contains("nix flake check"))
        {
            assert!(run.contains("--override-input nixpkgs https://channels.nixos.org/${{ matrix.channel }}/nixexprs.${{ matrix.archive }}"));
            assert!(run.contains("--no-write-lock-file"));
        }
    }
    assert!(job["steps"].as_sequence().unwrap().iter().any(|step| {
        step["run"].as_str().is_some_and(|run| {
            run.contains(".#checks.x86_64-linux.host-packages.drvPath")
                && run.contains("--option abort-on-warn true")
        })
    }));
    let flake = std::fs::read_to_string(crate::root().join("flake.nix")).unwrap();
    assert!(flake.contains(
        "inputs.nixpkgs.url = \"https://channels.nixos.org/nixos-unstable/nixexprs.tar.zst\""
    ));
}

#[test]
fn nix_install_instructions_preserve_the_system_input() {
    let guide = std::fs::read_to_string(crate::root().join("docs/install.md")).unwrap();
    let nixos = guide
        .split("## NixOS\n")
        .nth(1)
        .unwrap()
        .split("## Compositors\n")
        .next()
        .unwrap();
    assert!(
        !nixos.contains("nixpkgs.url ="),
        "adding Mandara must not replace the system's channel"
    );
    assert!(nixos.contains("inputs.mandara.inputs.nixpkgs.follows = \"nixpkgs\";"));
    let lock: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(crate::root().join("flake.lock")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        lock["nodes"]["nixpkgs"]["original"]["url"],
        "https://channels.nixos.org/nixos-unstable/nixexprs.tar.zst"
    );
}

#[test]
fn every_release_refreshes_the_built_in_app_templates_without_failing_or_a_token() {
    let workflow = std::fs::read_to_string(crate::root().join(".github/workflows/release.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&workflow).unwrap();
    let steps = workflow["jobs"]["version"]["steps"].as_sequence().unwrap();
    let runs = |needle: &str| steps.iter().filter(|step| step["run"].as_str().is_some_and(|run| run.contains(needle))).count();
    // The snapshot never decides whether a release happens: no step syncs
    // it before the bump has compared the hashes; the bump refreshes it
    // itself once a release is happening, and its commit stages it.
    assert_eq!(runs("cargo xtask templates sync"), 0, "no separate sync step ahead of the bump");
    let bump = steps.iter().find(|step| step["run"].as_str().is_some_and(|run| run.contains("cargo xtask bump"))).expect("the Version job bumps");
    let run = bump["run"].as_str().unwrap();
    assert!(run.contains("--refresh-templates") && run.contains("--commit"), "the release commit carries a fresh snapshot");
    assert!(bump["continue-on-error"].is_null(), "a licence that is no longer MIT still stops the release");
    assert!(no_token(&bump["env"]), "the sync reads public repositories without a token");
    let main = std::fs::read_to_string(crate::root().join("xtask/src/main.rs")).unwrap();
    assert!(main.contains("\"sync\".to_string(), \"--keep-on-failure\".to_string()"), "an unreachable GitHub or a broken upstream keeps the committed snapshot");
    assert!(!main.contains("\"--pinned\".to_string()"), "the release takes the newest upstream commits");
    let refresh = main.find("--refresh-templates\")").expect("bump knows --refresh-templates");
    let lock = main.find("refresh_lock(None)?").unwrap();
    let commit = main.find("[\"commit\", \"--quiet\"").unwrap();
    assert!(refresh < lock && lock < commit, "the snapshot is refreshed after the release is decided and before its commit");
    assert!(main.contains("\"add\", \"-A\"") && main.contains("\"crates\""), "the release commit stages crates/");
    assert!(crate::templates::OUT_DIR.starts_with("crates/"));
    assert!(mandara_version::manifest::UNHASHED.contains(&crate::templates::OUT_DIR), "the snapshot is not part of any component hash");
}

/// Every `run:` script of `job` in `workflow`, joined.
fn job_scripts(workflow: &serde_yaml_ng::Value, job: &str) -> String {
    workflow["jobs"][job]["steps"].as_sequence().into_iter().flatten().filter_map(|step| step["run"].as_str()).collect::<Vec<_>>().join("\n")
}

/// Companions are built, smoke-tested, checked and published with every
/// build of the shell, and the update manifest carries them.
#[test]
fn companions_ship_with_every_release_build_and_ci_checks_them() {
    let read = |file: &str| serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&std::fs::read_to_string(crate::root().join(".github/workflows").join(file)).unwrap()).unwrap();
    let (release, ci) = (read("release.yml"), read("ci.yml"));
    for c in mandara_version::companions::ALL {
        let handshake = format!("{} {}", c.binary, mandara_version::companions::INFO_FLAG);
        // `xtask build` builds them (buildinfo) and `xtask dist` packs them;
        // the jobs that can run their binaries ask each one for its handshake.
        for job in ["build", "build-musl"] {
            let run = job_scripts(&release, job);
            assert!(run.contains(&handshake), "release.yml {job}: no `{handshake}`");
            assert!(run.contains("-- build ") && (run.contains("xtask dist") || run.contains("-- dist ")), "release.yml {job}: builds and packs with xtask");
        }
        let freebsd = job_scripts(&release, "build-freebsd");
        assert!(freebsd.contains(&format!("release/{}", c.binary)) && freebsd.contains("readelf -d"), "release.yml build-freebsd: the NEEDED check must cover {}", c.binary);
        let publish = job_scripts(&release, "publish");
        assert!(publish.contains("companions: (reduce .[] as $p ({}; . * ($p.companions // {})))"), "update.json must merge every part's companions");
        let names = publish.lines().find(|l| l.trim_start().starts_with("for name in mandara ")).unwrap_or_default();
        assert!(names.split_whitespace().any(|w| w.trim_end_matches(';') == c.binary), "stable download names must cover {}", c.binary);
        // The Arch binary recipe gets its checksums, and the AUR one is that
        // same recipe, so it gains the companion with the release that
        // ships it.
        let id = c.id.to_ascii_uppercase().replace('-', "_");
        for arch in ["X86_64", "X86_64_V3", "AARCH64"] {
            assert!(publish.contains(&format!("s/@SHA_{id}_{arch}@/$(sha {} ", c.binary)), "the Arch recipe must carry {}'s {arch} checksum", c.binary);
        }
        assert!(publish.contains("dist/PKGBUILD > packaging/aur/mandara-shell-bin/PKGBUILD"), "the AUR -bin recipe must be the release's own");
        assert!(publish.contains("makepkg --printsrcinfo > .SRCINFO"), "the AUR .SRCINFO must follow its recipe");
        // Binaries that fail their own check are kept, companions included.
        for job in ["build", "build-musl"] {
            let kept = release["jobs"][job]["steps"].as_sequence().into_iter().flatten().any(|step| {
                step["if"].as_str() == Some("failure()") && step["uses"].as_str().is_some_and(|u| u.starts_with("actions/upload-artifact@")) && step["with"]["path"].as_str().is_some_and(|p| p.contains(&format!("release/{}\n", c.binary)) || p.trim_end().ends_with(&format!("release/{}", c.binary)))
            });
            assert!(kept, "release.yml {job}: a failed {} isn't kept", c.binary);
        }
        // CI: the test job and the musl job run it; the Nix package has it.
        assert!(job_scripts(&ci, "test").contains(&format!("./target/debug/{handshake}")), "ci.yml test");
        assert!(job_scripts(&ci, "test").contains(&format!("--companion {}", c.id)), "ci.yml test: installer dry run with the companion");
        let musl = job_scripts(&ci, "musl");
        assert!(musl.contains(&format!("-p {}", c.package)) && musl.contains(&handshake), "ci.yml musl");
        assert!(job_scripts(&ci, "nix").contains(&format!("./result/bin/{handshake}")), "ci.yml nix");
        let nix = std::fs::read_to_string(crate::root().join("nix/package.nix")).unwrap();
        assert!(nix.contains(&format!("\"{}\"", c.package)), "nix/package.nix must build {}", c.package);
        // Arch: the binary recipe downloads it (the committed AUR copy is the
        // newest release's, so it has the companion once a release does);
        // the source recipes build it.
        let template = std::fs::read_to_string(crate::root().join("packaging/arch/PKGBUILD.in")).unwrap();
        assert!(template.contains(&format!("{}-$pkgver-x86_64-linux-gnu.tar.zst", c.binary)) && template.contains(&format!("bin/{}", c.binary)) && template.contains(&format!("@SHA_{id}_X86_64@")), "packaging/arch/PKGBUILD.in");
        for recipe in ["packaging/aur/mandara-shell/PKGBUILD", "packaging/aur/mandara-shell-git/PKGBUILD"] {
            let text = std::fs::read_to_string(crate::root().join(recipe)).unwrap();
            assert!(text.contains(&format!("-p {}", c.package)) && text.contains(&format!("target/release/{}", c.binary)), "{recipe}");
        }
    }
}

/// xtask shares crates with the shell, but runs in jobs without `nasm` (the
/// version bump, signing, the plugin builds): the video codecs' assembly is
/// only asked for by the programs that play video.
#[test]
fn xtask_builds_without_an_assembler() {
    let tree = std::process::Command::new(env!("CARGO"))
        .args(["tree", "--locked", "--offline", "-p", "xtask", "-e", "normal,build", "--prefix", "none", "-f", "{p} {f}"])
        .current_dir(crate::root())
        .output()
        .unwrap();
    assert!(tree.status.success(), "{}", String::from_utf8_lossy(&tree.stderr));
    let tree = String::from_utf8(tree.stdout).unwrap();
    assert!(tree.lines().any(|line| line.starts_with("mandara-config ")), "the tree lists xtask's crates");
    for line in tree.lines() {
        let codec = line.starts_with("rav1d ") || line.starts_with("rav1e ");
        assert!(!(codec && line.contains("asm")), "xtask would need nasm: {line}");
    }
}

/// `@NAME@` placeholders in `text` (release-time substitutions).
fn placeholders(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('@') {
        let after = &rest[start + 1..];
        let len = after.bytes().take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_').count();
        if len > 0 && after.as_bytes().get(len) == Some(&b'@') {
            found.push(&rest[start..start + len + 2]);
            rest = &after[len + 1..];
        } else {
            rest = after;
        }
    }
    found
}

/// The AUR recipes are built straight from a clone (the README's Arch
/// instructions) and submitted as they are: they carry real values for
/// their version, never a release-time placeholder, and each `.SRCINFO`
/// describes its PKGBUILD.
#[test]
fn committed_aur_recipes_are_complete() {
    assert_eq!(placeholders("a @SHA_X86_64@ b @@ c@d.e @V1@"), ["@SHA_X86_64@", "@V1@"]);
    assert!(placeholders(&std::fs::read_to_string(crate::root().join("packaging/arch/PKGBUILD.in")).unwrap()).contains(&"@VERSION@"));
    let aur = crate::root().join("packaging/aur");
    let mut recipes = 0;
    for dir in std::fs::read_dir(&aur).unwrap() {
        let dir = dir.unwrap().path();
        let (pkgbuild, srcinfo) = (std::fs::read_to_string(dir.join("PKGBUILD")).unwrap(), std::fs::read_to_string(dir.join(".SRCINFO")).unwrap());
        for (file, text) in [("PKGBUILD", &pkgbuild), (".SRCINFO", &srcinfo)] {
            assert!(placeholders(text).is_empty(), "{}/{file}: {:?}", dir.display(), placeholders(text));
        }
        let pkgver = pkgbuild.lines().find_map(|l| l.strip_prefix("pkgver=")).unwrap();
        assert_eq!(srcinfo.lines().find_map(|l| l.trim().strip_prefix("pkgver = ")), Some(pkgver), "{}: .SRCINFO is stale (makepkg --printsrcinfo)", dir.display());
        let sources = |text: &str, key: &str| text.lines().filter_map(|l| l.trim().strip_prefix(key)).count();
        for arch in ["", "_x86_64", "_aarch64"] {
            let (source, sums) = (format!("source{arch} = "), format!("sha256sums{arch} = "));
            assert_eq!(sources(&srcinfo, &source), sources(&srcinfo, &sums), "{}: {source}/{sums}", dir.display());
            for sum in srcinfo.lines().filter_map(|l| l.trim().strip_prefix(sums.as_str())).filter(|s| *s != "SKIP") {
                assert!(pkgbuild.contains(sum), "{}: .SRCINFO checksum {sum} isn't in its PKGBUILD", dir.display());
            }
        }
        recipes += 1;
    }
    assert_eq!(recipes, 3);
}

/// The binary recipe packages the build for the processor makepkg builds for,
/// and never an AVX2 build in a package for every x86_64 computer.
#[test]
#[cfg(target_os = "linux")]
fn the_arch_recipe_follows_makepkgs_processor() {
    let recipe = crate::root().join("packaging/arch/PKGBUILD.in");
    let packaged = |arch: &str, cflags: &str| {
        let script = r#"source "$1"; echo "$_tuned|${source_x86_64[*]##*/}|${sha256sums_x86_64[*]}""#;
        let out = std::process::Command::new("bash").args(["-euc", script, "bash"]).arg(&recipe).env("CARCH", arch).env("CFLAGS", cflags).output().expect("bash");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        let [tuned, sources, sums]: [String; 3] = text.trim_end().split('|').map(str::to_string).collect::<Vec<_>>().try_into().unwrap();
        // Each archive with its own checksum, in the same order.
        let (mut archives, mut checksums) = (Vec::new(), Vec::new());
        for (name, sum) in [("mandara", ""), ("mandara-agent", "AGENT_"), ("mandara-wallgen", "WALLGEN_"), ("mandara-boot-look", "BOOT_LOOK_")] {
            archives.push(format!("{name}-@VERSION@-x86_64-linux-gnu{tuned}.tar.zst"));
            checksums.push(format!("@SHA_{sum}X86_64{}@", if tuned.is_empty() { "" } else { "_V3" }));
        }
        assert_eq!(archives.len(), 1 + mandara_version::companions::ALL.len());
        assert_eq!((sources, sums), (archives.join(" "), checksums.join(" ")));
        tuned
    };
    let tuned = "-x86-64-v3";
    for (arch, cflags, want) in [
        ("x86_64", "", ""),
        ("x86_64", "-march=x86-64 -mtune=generic -O2", ""),
        ("x86_64", "-march=x86-64-v2 -O2", ""),
        ("x86_64", "-O3 -march=x86-64-v3", tuned),
        ("x86_64", "-march=x86-64-v4 -O2", tuned),
        ("x86_64", "-march=x86-64-v3 -O2 -march=x86-64", ""),
        ("x86_64", "-march=x86-64 -march=x86-64-v3", tuned),
        ("x86_64", "-mtune=x86-64-v3", ""),
        ("aarch64", "-march=armv8-a", ""),
    ] {
        assert_eq!(packaged(arch, cflags), want, "{arch} {cflags}");
    }
    let native = packaged("x86_64", "-march=native -O3");
    #[cfg(target_arch = "x86_64")]
    assert!(native.is_empty() || std::arch::is_x86_feature_detected!("avx2"), "an AVX2 build for a processor without it");
    #[cfg(not(target_arch = "x86_64"))]
    assert!(native.is_empty());
}

/// Only the step that publishes the wiki may write, after everything is built.
#[test]
fn the_wiki_is_built_without_a_token_and_published_from_main_alone() {
    let text = std::fs::read_to_string(crate::root().join(".github/workflows/wiki.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
    assert_eq!(workflow["permissions"]["contents"], "read");
    assert!(no_token(&workflow["env"]));
    let job = &workflow["jobs"]["publish"];
    assert!(no_token(&job["env"]));
    assert_eq!(job["if"], "github.ref == 'refs/heads/main'");
    let steps = job["steps"].as_sequence().unwrap();
    assert_eq!(steps[0]["with"]["persist-credentials"], false);
    assert_eq!(steps[0]["with"]["ref"], "main");
    let (publish, before) = steps.split_last().unwrap();
    assert!(before.iter().all(|step| no_token(&step["env"])));
    assert!(before.iter().any(|step| step["run"].as_str().is_some_and(|run| run.starts_with("cargo xtask wiki"))));
    assert!(publish["run"].as_str().unwrap().contains("push"));
}

#[test]
fn commits_on_main_never_cancel_each_others_ci() {
    let ci: serde_yaml_ng::Value = serde_yaml_ng::from_str(&std::fs::read_to_string(crate::root().join(".github/workflows/ci.yml")).unwrap()).unwrap();
    assert_eq!(ci["concurrency"]["group"].as_str(), Some("ci-${{ github.ref == 'refs/heads/main' && github.sha || github.ref }}"));
}

/// A release build reads only finished language packs, so tests that look up
/// a translation fail in one.
#[test]
fn the_source_recipes_test_mandara_as_ci_does() {
    for recipe in ["mandara-shell", "mandara-shell-git"] {
        let text = std::fs::read_to_string(crate::root().join("packaging/aur").join(recipe).join("PKGBUILD")).unwrap();
        let check = text.split("\ncheck() {").nth(1).and_then(|rest| rest.split("\n}").next()).expect("the recipe has a check()");
        let tests: Vec<&str> = check.lines().map(str::trim).filter(|line| line.starts_with("cargo test ")).collect();
        assert_eq!(tests.len(), 1, "{recipe}: {check}");
        assert!(tests[0].contains(" --frozen ") && !tests[0].contains("--release"), "{recipe}: {}", tests[0]);
    }
}
