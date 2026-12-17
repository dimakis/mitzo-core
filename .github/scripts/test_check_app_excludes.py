"""Tests for check-app-excludes.py, over small fixture repositories."""

import importlib.util
from pathlib import Path

HERE = Path(__file__).parent
spec = importlib.util.spec_from_file_location("check_app_excludes", HERE / "check-app-excludes.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

CI = """
jobs:
  rust-linux:
    name: Rust (ubuntu-latest)
    steps:
      - run: cargo clippy --workspace --all-targets --locked -- -D warnings
      - run: cargo test --workspace --locked{linux_extra}
  rust-macos:
    name: Rust (macos-latest)
    steps:
      - run: cargo clippy --workspace {mac_excl} --all-targets --locked -- -D warnings
      - run: cargo test --workspace {mac_excl} --locked
"""


def repo(tmp_path: Path, members: str, mac_excl: str, linux_extra: str = "") -> Path:
    (tmp_path / "Cargo.toml").write_text(f"[workspace]\nmembers = {members}\n")
    gw = tmp_path / "apps/gateway"
    gw.mkdir(parents=True)
    (gw / "Cargo.toml").write_text('[package]\nname = "mitzo-gateway"\n')
    wf = tmp_path / ".github/workflows"
    wf.mkdir(parents=True)
    (wf / "ci.yml").write_text(CI.format(mac_excl=mac_excl, linux_extra=linux_extra))
    return tmp_path


def test_an_excluded_app_crate_passes(tmp_path):
    root = repo(tmp_path, '["crates/*", "apps/gateway"]', "--exclude mitzo-gateway")
    assert mod.check(root) == []


def test_an_app_crate_built_on_macos_fails(tmp_path):
    root = repo(tmp_path, '["crates/*", "apps/gateway"]', "")
    problems = mod.check(root)
    assert len(problems) == 2
    assert all("--exclude mitzo-gateway" in p for p in problems)


def test_linux_must_cover_every_crate(tmp_path):
    root = repo(
        tmp_path,
        '["crates/*", "apps/gateway"]',
        "--exclude mitzo-gateway",
        linux_extra=" --exclude mitzo-gateway",
    )
    assert any("must cover every crate" in p for p in mod.check(root))


def test_no_app_crates_yet_passes(tmp_path):
    root = repo(tmp_path, '["crates/*"]', "--exclude mitzo-gateway")
    assert mod.check(root) == []
