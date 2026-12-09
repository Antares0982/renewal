use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::process::{Command, Output};

fn assert_output(output: Output, success: bool, expected: &[&str]) {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{text}");
    for needle in expected {
        assert!(text.contains(needle), "missing {needle:?} in {text}");
    }
}

fn command_path(name: &str) -> String {
    let output = Command::new("sh")
        .args(["-c", "command -v \"$1\"", "sh", name])
        .output()
        .unwrap();
    assert!(output.status.success(), "missing {name}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

#[test]
fn cli_regression() {
    let root = std::env::temp_dir().join(format!("renewal-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let bin = root.join("bin");
    let repo = root.join("config repo #1");
    let trace = root.join("commands");
    let build_output = root.join("build-output");
    let last_build_dir = root.join("build-dir");
    let result = repo.join("result");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&build_output).unwrap();
    fs::create_dir_all(repo.join("hosts/example")).unwrap();
    fs::write(repo.join(".gitignore"), "/result\n").unwrap();
    fs::write(repo.join("hosts/example/flake.nix"), "{}\n").unwrap();
    let shell = command_path("sh");
    let git = command_path("git");
    let git = git.as_str();
    symlink(command_path("ln"), bin.join("ln")).unwrap();
    for args in [
        vec!["init", "-b", "master"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Initial",
        ],
    ] {
        assert_output(
            Command::new(git)
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap(),
            true,
            &[],
        );
    }
    for (name, body) in [
        (
            "git",
            format!(
                "printf 'git %s\\n' \"$*\" >> \"$TRACE\"\nif [ \"$1\" = \"${{FAIL_GIT-}}\" ]; then echo git-test-failure >&2; exit 23; fi\nexec '{git}' \"$@\""
            ),
        ),
        (
            "nix",
            r#"printf 'nix %s\n' "$*" >> "$TRACE"
if [ "$1" = "${FAIL_NIX-}" ]; then echo nix-test-failure >&2; exit 24; fi
if [ "$1" = build ]; then
    for arg do [ "$arg" != --no-link ] || exit 0; done
    ln -sfn "$BUILD_OUTPUT" result || exit 28
fi
if [ "$1" = eval ]; then
    [ "$2" = --impure ] && [ "$3" = --expr ] &&
    [ "$4" = 'builtins.getFlake (builtins.getEnv "RENEWAL_HOST_FLAKE")' ] &&
    [ "$5" = --apply ] &&
    [ "$6" = 'flake: builtins.attrNames (flake.darwinConfigurations or {})' ] &&
    [ "$7" = --json ] || exit 25
    case "$RENEWAL_HOST_FLAKE" in
        */hosts/example) echo '["example"]' ;;
        */hosts/linux) echo '[]' ;;
        *) echo invalid-flake >&2; exit 26 ;;
    esac
fi"#
            .into(),
        ),
        (
            "nixos-rebuild",
            r#"printf 'nixos-rebuild %s\n' "$*" >> "$TRACE"
case "$1" in
    build)
        [ "$2" = --flake ] && [ -f "${3%#*}/flake.nix" ] || exit 28
        printf '%s\n' "$PWD" > "$LAST_BUILD_DIR"
        echo build-stdout
        echo build-stderr >&2
        ln -sfn "$BUILD_OUTPUT" result || exit 28 ;;
    switch)
        IFS= read -r build_dir < "$LAST_BUILD_DIR" && [ -L "$build_dir/result" ] || exit 29 ;;
esac
if [ "$1" = "${FAIL_REBUILD-}" ]; then echo rebuild-test-failure >&2; exit 27; fi"#
                .into(),
        ),
        (
            "sudo",
            "printf 'sudo %s\\n' \"$*\" >> \"$TRACE\"\nexit 0".into(),
        ),
        ("date", "echo 2026-10-05-12-00".into()),
    ] {
        let path = bin.join(name);
        fs::write(&path, format!("#!{}\n{body}\n", shell.trim())).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |args: &[&str], vars: &[(&str, &std::ffi::OsStr)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_renewal"));
        cmd.args(args)
            .current_dir(&repo)
            .env("NIX_DOT_FILES", &repo)
            .env("PATH", &bin)
            .env("TRACE", &trace)
            .env("BUILD_OUTPUT", &build_output)
            .env("LAST_BUILD_DIR", &last_build_dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("FAIL_GIT")
            .env_remove("FAIL_NIX")
            .env_remove("FAIL_NOM")
            .env_remove("FAIL_REBUILD");
        for (key, value) in vars {
            cmd.env(key, value);
        }
        cmd.output().unwrap()
    };
    let missing = root.join("missing");
    assert_output(
        run(
            &["--completions", "zsh"],
            &[("NIX_DOT_FILES", missing.as_os_str())],
        ),
        true,
        &["#compdef renewal", "--branch", "--no-tag", "--completions"],
    );
    assert!(!trace.exists(), "completion must not execute commands");
    for (path, expected) in [
        (missing.as_os_str(), "cannot access repository directory"),
        (std::ffi::OsStr::new(""), "NIX_DOT_FILES is empty"),
    ] {
        assert_output(
            run(&[], &[("NIX_DOT_FILES", path)]),
            false,
            &[expected, "NIX_DOT_FILES"],
        );
    }
    assert_output(
        run(
            &[],
            &[(
                "NIX_DOT_FILES",
                repo.join("hosts/example/flake.nix").as_os_str(),
            )],
        ),
        false,
        &["not a directory", "NIX_DOT_FILES"],
    );
    for args in [&[][..], &["--build-only"][..]] {
        assert_output(
            run(args, &[("NIX_DOT_FILES", root.as_os_str())]),
            false,
            &[
                "Git working tree",
                "not a git repository",
                "status",
                "NIX_DOT_FILES",
            ],
        );
    }
    assert_output(
        run(&[], &[("PATH", missing.as_os_str())]),
        false,
        &["could not run", "git", "PATH", repo.to_str().unwrap()],
    );
    #[cfg(target_os = "linux")]
    let host_args = ["--remote", "example"];
    #[cfg(target_os = "macos")]
    let host_args = ["--hostname", "example"];
    let build = [&host_args[..], &["--build-only"]].concat();
    #[cfg(target_os = "macos")]
    {
        let linux = repo.join("hosts/linux");
        fs::create_dir(&linux).unwrap();
        fs::write(linux.join("flake.nix"), "{}\n").unwrap();
        let detect = ["--build-only", "--no-pull"];
        let output = run(&detect, &[]);
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_output(output, true, &["Auto-detected darwin host: example"]);
        assert_output(
            run(&detect, &[("FAIL_NIX", "eval".as_ref())]),
            false,
            &[
                "could not inspect Darwin host",
                "nix-test-failure",
                "no darwinConfigurations found",
            ],
        );
        let broken = repo.join("hosts/broken");
        fs::create_dir(&broken).unwrap();
        fs::write(broken.join("flake.nix"), "broken\n").unwrap();
        assert_output(
            run(&detect, &[]),
            true,
            &[
                "could not inspect Darwin host \"broken\"",
                "invalid-flake",
                "Auto-detected darwin host: example",
            ],
        );
        let output = run(&build, &[]);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("could not inspect Darwin host"));
        assert_output(output, true, &["Done!"]);
        fs::remove_dir_all(broken).unwrap();
        fs::remove_dir_all(linux).unwrap();
    }
    fs::write(&trace, "").unwrap();
    assert_output(
        run(&build, &[]),
        true,
        &["no upstream", "skipping git pull", "Done!"],
    );
    assert_eq!(fs::read_link(&result).unwrap(), build_output);
    let commands = fs::read_to_string(&trace).unwrap();
    #[cfg(target_os = "linux")]
    let native_build = "nixos-rebuild build --flake ./hosts/example#example -L --show-trace";
    #[cfg(target_os = "macos")]
    let native_build = "nix build -L ./hosts/example#darwinConfigurations.example.config.system.build.toplevel --show-trace";
    assert!(
        commands.lines().any(|line| line == native_build),
        "{commands}"
    );
    assert!(
        !commands.contains(" switch ") && !commands.contains("git tag "),
        "{commands}"
    );
    fs::write(repo.join("dirty"), "uncommitted").unwrap();
    assert_output(
        run(&host_args, &[]),
        false,
        &["not clean", "dirty", "Commit or stash"],
    );
    assert_output(run(&build, &[]), true, &["Done!"]);
    fs::remove_file(repo.join("dirty")).unwrap();
    for (command, context) in [
        ("status", "Git working tree"),
        ("rev-parse", "current Git branch"),
        ("checkout", "check out Git branch"),
        ("for-each-ref", "query upstream"),
    ] {
        assert_output(
            run(&build, &[("FAIL_GIT", command.as_ref())]),
            false,
            &[context, "git-test-failure", "23", repo.to_str().unwrap()],
        );
    }
    let update = [&build[..], &["--update"]].concat();
    assert_output(
        run(&update, &[("FAIL_NIX", "flake".as_ref())]),
        false,
        &[
            "update the host flake lock",
            "nix-test-failure",
            "24",
            "hosts/example",
        ],
    );
    #[cfg(target_os = "linux")]
    let (fail_build, build_errors) = (
        ("FAIL_REBUILD", "build".as_ref()),
        [
            "failed to build configuration",
            "rebuild-test-failure",
            "27",
        ],
    );
    #[cfg(target_os = "macos")]
    let (fail_build, build_errors) = (
        ("FAIL_NIX", "build".as_ref()),
        ["failed to build configuration", "nix-test-failure", "24"],
    );
    assert_output(run(&build, &[fail_build]), false, &build_errors);
    let nom = bin.join("nom");
    fs::write(
        &nom,
        format!(
            r#"#!{shell}
if [ "$1" = --version ]; then echo nom-probe; exit 0; fi
printf 'nom %s\n' "$*" >> "$TRACE"
case "$1" in
    --json)
        while IFS= read -r line; do printf 'nom-input %s\n' "$line"; done
        exit "${{FAIL_NOM:-0}}" ;;
    build) exec nix "$@" ;;
    *) exit 28 ;;
esac
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&nom, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&trace, "").unwrap();
    let output = run(&build, &[]);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("nom-probe"));
    let commands = fs::read_to_string(&trace).unwrap();
    #[cfg(target_os = "linux")]
    let assert_temp_clean = || {
        let path = fs::read_to_string(&last_build_dir).unwrap();
        let path = std::path::Path::new(path.trim_end());
        assert!(
            !path.exists(),
            "temporary build directory remains at {path:?}"
        );
    };
    #[cfg(target_os = "linux")]
    {
        assert_output(
            output,
            true,
            &["Done!", "nom-input build-stdout", "nom-input build-stderr"],
        );
        assert!(commands.contains("nom --json"), "{commands}");
        let monitored_build = format!("{native_build} --log-format internal-json");
        assert!(
            commands.lines().any(|line| line == monitored_build),
            "{commands}"
        );
        fs::write(&trace, "").unwrap();
        assert_output(
            run(&host_args, &[("FAIL_NOM", "31".as_ref())]),
            false,
            &["nom --json failed", "31"],
        );
        assert!(!fs::read_to_string(&trace).unwrap().contains(" switch "));
        assert_temp_clean();
    }
    #[cfg(target_os = "macos")]
    {
        assert_output(output, true, &["Done!"]);
        assert!(
            commands.contains(&native_build.replacen("nix", "nom", 1)),
            "{commands}"
        );
        let switch = [&host_args[..], &["--no-tag"]].concat();
        fs::remove_file(&result).unwrap();
        assert_output(run(&switch, &[]), true, &[]);
        assert!(!result.is_symlink());
        assert!(
            fs::read_to_string(&trace)
                .unwrap()
                .contains(&format!("{native_build} --no-link"))
        );
    }
    fs::write(&trace, "").unwrap();
    assert_output(run(&host_args, &[fail_build]), false, &build_errors);
    let commands = fs::read_to_string(&trace).unwrap();
    assert!(
        !commands.contains(" switch ") && !commands.contains("git tag "),
        "{commands}"
    );
    #[cfg(target_os = "linux")]
    assert_temp_clean();
    for mode in [0o644, 0o755] {
        fs::write(&nom, format!("#!{}\nexit 1\n", shell.trim())).unwrap();
        fs::set_permissions(&nom, fs::Permissions::from_mode(mode)).unwrap();
        fs::write(&trace, "").unwrap();
        assert_output(run(&build, &[]), true, &["Done!"]);
        assert!(
            fs::read_to_string(&trace)
                .unwrap()
                .lines()
                .any(|line| line == native_build)
        );
    }
    fs::remove_file(nom).unwrap();
    #[cfg(target_os = "linux")]
    {
        let hostname = hostname::get().unwrap().into_string().unwrap();
        let local_host = repo.join("hosts").join(&hostname);
        fs::create_dir_all(&local_host).unwrap();
        fs::write(local_host.join("flake.nix"), "{}\n").unwrap();
        assert_output(
            Command::new(git)
                .args(["add", "hosts"])
                .current_dir(&repo)
                .output()
                .unwrap(),
            true,
            &[],
        );
        assert_output(
            Command::new(git)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--allow-empty",
                    "-m",
                    "Add local host",
                ])
                .current_dir(&repo)
                .output()
                .unwrap(),
            true,
            &[],
        );
        fs::remove_file(&result).unwrap();
        for (args, name, expected) in [
            (
                vec!["--no-tag"],
                hostname.as_str(),
                format!("nixos-rebuild switch --flake ./hosts/{hostname}#{hostname} --sudo"),
            ),
            (
                vec!["--remote", "user@example:example", "--no-tag"],
                "example",
                "nixos-rebuild switch --flake ./hosts/example#example --target-host user@example --sudo".into(),
            ),
        ] {
            fs::write(&trace, "").unwrap();
            assert_output(run(&args, &[]), true, &[]);
            let commands = fs::read_to_string(&trace).unwrap();
            let mut rebuilds = commands.lines().filter(|line| line.starts_with("nixos-rebuild "));
            let build = format!("nixos-rebuild build --flake ./hosts/{name}#{name} -L --show-trace");
            assert_eq!(rebuilds.next(), Some(build.as_str()), "{commands}");
            assert_eq!(rebuilds.next(), Some(expected.as_str()), "{commands}");
            assert_eq!(rebuilds.next(), None, "{commands}");
            assert!(!commands.lines().any(|line| line.starts_with("sudo ")), "{commands}");
            assert_temp_clean();
            if args == ["--no-tag"] {
                assert!(!result.is_symlink());
                symlink(&local_host, &result).unwrap();
            } else {
                assert_eq!(fs::read_link(&result).unwrap(), local_host);
            }
        }
        fs::write(&trace, "").unwrap();
        assert_output(
            run(&[], &[("FAIL_REBUILD", "switch".as_ref())]),
            false,
            &["failed to switch local NixOS configuration", "27"],
        );
        assert_eq!(fs::read_link(&result).unwrap(), local_host);
        assert_temp_clean();
        let commands = fs::read_to_string(&trace).unwrap();
        assert!(
            !commands.lines().any(|line| line.starts_with("sudo ")
                || line.starts_with("git tag ")
                || line.starts_with("git push ")),
            "{commands}"
        );
    }
    assert_output(
        run(&host_args, &[("FAIL_GIT", "push".as_ref())]),
        false,
        &[
            "system switch succeeded",
            "was created",
            "git-test-failure",
            "retry: git push origin 'example-2026-10-05-12-00'",
        ],
    );
    assert_output(
        Command::new(git)
            .args(["tag", "--list"])
            .current_dir(&repo)
            .output()
            .unwrap(),
        true,
        &["example-2026-10-05-12-00"],
    );
    fs::remove_file(repo.join("hosts/example/flake.nix")).unwrap();
    assert_output(
        run(&build, &[]),
        false,
        &["cannot access host flake", "hosts/example/flake.nix"],
    );
    fs::remove_dir_all(root).unwrap();
}
