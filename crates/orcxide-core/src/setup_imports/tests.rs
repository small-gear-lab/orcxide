use super::*;

/// What the only configuration of a directory offers.
fn offered(name: &str, files: &[(&str, &str)]) -> Vec<SetupCandidate> {
    let root = std::env::temp_dir().join(format!("orcxide-imports-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (file, content) in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, content).expect("write");
    }
    let found = setup_candidates(&root);
    let _ = fs::remove_dir_all(&root);
    found
}

#[test]
fn a_lock_file_says_which_manager_installs() {
    let only = |files: &[(&str, &str)]| offered("lock", files).pop().map(|c| (c.setup, c.files));
    let package = ("package.json", "{}");
    assert_eq!(
        only(&[package, ("pnpm-lock.yaml", "")]),
        Some(("pnpm install".to_owned(), vec!["pnpm-lock.yaml".to_owned()]))
    );
    assert_eq!(only(&[package]).expect("guess").0, "npm install");
    assert_eq!(
        only(&[("package.json", r#"{"packageManager":"yarn@4"}"#)])
            .expect("named")
            .0,
        "yarn install"
    );
    assert_eq!(only(&[package, ("yarn.lock", ""), ("bun.lock", "")]), None);
    assert_eq!(only(&[("yarn.lock", "")]), None);
}

#[test]
fn the_configurations_of_tools_are_read_in_their_order() {
    let found = offered(
        "order",
        &[
            (
                ".superset/config.json",
                r#"{"setup":["a"],"run":"x","teardown":"c"}"#,
            ),
            (
                ".superset/config.local.json",
                r#"{"setup":{"before":"z","after":"b"}}"#,
            ),
            (
                ".conductor/settings.toml",
                "[scripts]\nsetup='s'\nrun='r'\n",
            ),
            (
                ".codex/environments/environment.toml",
                "[setup]\nscript='cp $CODEX_SOURCE_TREE_PATH/.env .'\n[actions.build]\n",
            ),
            (
                "cmux.json",
                r#"{"commands":[{"name":"run","command":"r"},{"title":" Project  Setup","command":"m","x":1}]}"#,
            ),
            (
                ".cursor/environment.json",
                "{ // c\n \"install\": \"u // not\", /* d */ }",
            ),
            (
                ".capy/setup.json",
                r#"{"scripts":{"initialize":"i","refresh":"f"}}"#,
            ),
        ],
    );
    let setups: Vec<&str> = found.iter().map(|c| c.setup.as_str()).collect();
    assert_eq!(
        setups,
        [
            "z\na\nb",
            "s",
            "cp $ORCA_ROOT_PATH/.env .",
            "m",
            "u // not",
            "i"
        ]
    );
    assert_eq!(found[0].archive.as_deref(), Some("c"));
    assert_eq!(found[0].skipped, ["run"]);
    assert_eq!(found[1].skipped, ["scripts.run"]);
    assert_eq!(found[2].skipped, ["[actions.build]"]);
    assert_eq!(found[3].skipped, ["commands.1.x"]);
}

#[test]
fn what_a_runner_or_a_container_does_is_taken_only_as_far_as_a_shell_can() {
    let found = offered(
        "runner",
        &[
            (
                ".github/workflows/copilot-setup-steps.yml",
                "jobs:\n  copilot-setup-steps:\n    steps:\n      - uses: actions/checkout@v4\n      - uses: actions/setup-node@v4\n      - run: sudo apt-get update\n      - run: make $GITHUB_WORKSPACE\n        working-directory: web\n        shell: bash\n      - run: echo ${{ x }}\n",
            ),
            (
                ".devcontainer.json",
                r#"{"postCreateCommand":["npm","ci"],"onCreateCommand":"ls ${containerWorkspaceFolder}","postStartCommand":"s","updateContentCommand":["a b"]}"#,
            ),
        ],
    );
    assert_eq!(
        found[0].setup,
        "#!/usr/bin/env bash\n(\ncd web || exit 1\nset -o pipefail\nmake ${ORCA_WORKTREE_PATH}\n)"
    );
    assert_eq!(
        found[0].skipped,
        ["steps.1.uses", "steps.2.run", "steps.4.run"]
    );
    assert_eq!(found[1].setup, "ls ${ORCA_WORKTREE_PATH}\nnpm ci");
    assert_eq!(
        found[1].skipped,
        ["postStartCommand", "updateContentCommand"]
    );
}
