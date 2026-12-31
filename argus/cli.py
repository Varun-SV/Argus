"""Argus CLI — ``argus init / run / roam / providers / tokens / gui``."""

from __future__ import annotations

import sys
import time
from codecs import lookup
from io import TextIOWrapper
from pathlib import Path
from typing import Optional

import click
from rich.console import Console
from rich.table import Table

from argus import __version__
from argus import config as _config
from argus.config import init_project
from argus.engine.results import RunResult, StepResult, load_runs
from argus.engine.spec import SpecError, discover_tests, load_spec
from argus.engine.verdicts import count_verdicts, describe_verdicts
from argus.providers.base import ProviderError
from argus.secrets import ArgusSecretStore, SecretStoreError
from argus.tokens import TokenTracker

console = Console(highlight=False)

_GLYPH = {"pass": "[green]✓[/green]", "fail": "[red]✗[/red]",
          "error": "[orange3]✗[/orange3]", "skipped": "[dim]⊘[/dim]"}


@click.group()
@click.version_option(__version__, prog_name="argus")
def main() -> None:
    """Argus — universal application testing driven by multimodal LLMs."""

    # A redirected Windows console can use a legacy code page. A diagnostic
    # glyph or user-supplied label must not turn a valid run into an error.
    # Keep the caller's encoding and escape only unrepresentable characters.
    if (
        isinstance(sys.stdout, TextIOWrapper)
        and sys.stdout.errors in {"strict", "surrogateescape"}
        and lookup(sys.stdout.encoding).name != "utf-8"
    ):
        sys.stdout.reconfigure(errors="backslashreplace")


def load_config():
    """The project's configuration; a setting that can't be used ends the command."""
    try:
        return _config.load_config()
    except ValueError as exc:
        _die(str(exc))


# ---------------------------------------------------------------- init ----


@main.command()
def init() -> None:
    """Create .argus/ with a starter config and example test."""
    argus_dir = init_project()
    console.print(f"[green]✓[/green] initialized [bold]{argus_dir}[/bold]")
    console.print("  edit [cyan].argus/config.yaml[/cyan] to pick your provider/model")
    console.print("  example test: [cyan].argus/notepad.test.yaml[/cyan]")
    console.print("  then: [bold]argus run[/bold]")


@main.group("secrets")
def secrets_group() -> None:
    """Manage per-user Argus secrets without putting values in command arguments."""


@secrets_group.command("set")
@click.argument("ref")
@click.option("--stdin", "from_stdin", is_flag=True,
              help="Read the value from standard input instead of a hidden prompt.")
@click.option("--file", "value_file", type=click.Path(exists=True, dir_okay=False,
              path_type=Path), help="Read the value from a local file.")
def secrets_set(ref: str, from_stdin: bool, value_file: Optional[Path]) -> None:
    """Create or replace SECRET://ARGUS/NAME for the current user."""
    if from_stdin and value_file is not None:
        raise click.UsageError("choose either --stdin or --file")
    try:
        if from_stdin:
            value = sys.stdin.read()
        elif value_file is not None:
            value = value_file.read_text(encoding="utf-8")
        else:
            value = click.prompt("Secret value", hide_input=True, confirmation_prompt=True)
        ArgusSecretStore().set(ref, value)
    except (OSError, UnicodeError, SecretStoreError) as exc:
        raise click.ClickException(str(exc)) from None
    console.print("Secret saved.")


@secrets_group.command("list")
def secrets_list() -> None:
    """List stored references, never their values."""
    try:
        refs = ArgusSecretStore().list_refs()
    except SecretStoreError as exc:
        raise click.ClickException(str(exc)) from None
    for ref in refs:
        console.print(ref)


@secrets_group.command("remove")
@click.argument("ref")
def secrets_remove(ref: str) -> None:
    """Remove one stored reference."""
    if not click.confirm(f"Remove {ref}?", default=False):
        return
    try:
        removed = ArgusSecretStore().delete(ref)
    except SecretStoreError as exc:
        raise click.ClickException(str(exc)) from None
    console.print("Secret removed." if removed else "Secret reference was not found.")


# ----------------------------------------------------------------- run ----


@main.command()
@click.argument("test", required=False)
@click.option("--minutes", type=float, default=None, help="Time budget in minutes.")
@click.option("--max-tokens", type=int, default=None,
              help="Token budget (ignored for ollama — it is local and free).")
@click.option("--dry-run", is_flag=True, help="Parse specs and show steps without running them.")
def run(test: Optional[str], minutes: Optional[float], max_tokens: Optional[int],
        dry_run: bool = False) -> None:
    """Run one test file, or every .argus/*.test.yaml when TEST is omitted."""
    cfg = load_config()
    paths = _resolve_tests(test, cfg.project_dir)

    tracker = TokenTracker()
    try:
        provider = cfg.make_provider(tracker)
    except ProviderError as exc:
        _die(str(exc))

    console.print(
        f"[dim]Argus v{__version__} · provider:[/dim] [cyan]{provider.describe()}[/cyan]"
    )

    exit_code = 0
    for path in paths:
        try:
            spec = load_spec(path)
        except SpecError as exc:
            console.print(f"[red]✗[/red] {path.name}: {exc}")
            exit_code = max(exit_code, 2)
            continue

        if dry_run:
            console.print(f"\n[bold]{path.name}[/bold] ({len(spec.steps)} steps, adapter: {spec.adapter})")
            for i, step in enumerate(spec.steps):
                from argus.engine.spec import AssertStep
                kind = step.kind
                text = step.describe() if isinstance(step, AssertStep) else step.text
                console.print(f"  {i+1}. [{kind}] {text}")
            continue

        from argus.adapters import AdapterError, create_adapter

        try:
            adapter = create_adapter(spec.adapter)
        except AdapterError as exc:
            console.print(f"[red]✗[/red] {path.name}: {exc}")
            exit_code = max(exit_code, 2)
            continue

        console.print(f"\n[dim]Running[/dim] [bold]{path.name}[/bold][dim]…[/dim]")
        budget = cfg.make_budget(tracker, minutes, max_tokens)

        from argus.engine.runner import run_test

        import time as _time
        stamp = _time.strftime("%Y%m%d-%H%M%S")
        safe = "".join(c if c.isalnum() or c in "-_." else "_" for c in path.name)
        shots_dir = cfg.argus_dir / "runs" / f"{stamp}-{safe}" / "shots"
        ks = cfg.make_knowledge_store()
        result = run_test(
            spec, provider, adapter, budget,
            on_step=_print_step,
            warn=lambda msg: console.print(f"[yellow]![/yellow] {msg}"),
            knowledge_store=ks,
            shots_dir=shots_dir,
            project_dir=cfg.project_dir,
            verdict_policy=cfg.verdict_policy,
        )
        if ks is not None:
            ks.close()
        _save_result(result, cfg.project_dir)
        _print_summary(result)
        exit_code = max(exit_code, result.exit_code)

    tracker.persist(cfg.project_dir)
    sys.exit(exit_code)


def _save_result(result, project_dir: Path) -> None:
    """Save to run history; a result without a reserved history place is reported, not saved."""
    from argus.engine.results import UnreservedRunError
    try:
        result.save(project_dir)
    except UnreservedRunError as exc:
        console.print(f"[yellow]![/yellow] {exc}")


def _print_step(sr: StepResult) -> None:
    glyph = _GLYPH.get(sr.status, "[dim]·[/dim]")
    dur = f"[dim]{sr.duration_s:.2f}s[/dim]" if sr.duration_s else ""
    console.print(f"  {glyph}  {sr.text}  {dur}")
    for act in sr.actions:
        console.print(f"     [dim]↳ {act}[/dim]")
    if sr.status == "fail" and sr.expected:
        console.print(f"       [dim]exp[/dim]  {sr.expected}")
        console.print(f"       [red]act[/red]  {sr.actual}")
    elif sr.note and sr.status != "pass":
        console.print(f"       [dim]{sr.note}[/dim]")


def _print_summary(result: RunResult) -> None:
    if result.error:
        console.print(f"[orange3]✗ {result.error}[/orange3]")
    tokens = result.tokens.get("total_tokens", 0)
    console.print(
        f"\n[green]{result.passed} passed[/green] · "
        f"[red]{result.failed} failed[/red] · "
        f"[dim]{result.skipped} skipped[/dim] · {result.duration_s:.1f}s · "
        f"{tokens} tokens · exit {result.exit_code}"
    )
    if result.verdicts:
        console.print(f"[dim]plain-language steps:[/dim] {describe_verdicts(result.verdicts)}")
    if result.pass_warning:
        console.print(f"[yellow]![/yellow] passed, but {result.pass_warning}")


def _resolve_tests(test: Optional[str], project_dir: Path) -> list:
    if test:
        path = Path(test)
        if not path.exists():
            path = project_dir / ".argus" / test
        if not path.exists():
            _die(f"test file not found: {test}")
        return [path]
    paths = discover_tests(project_dir)
    if not paths:
        _die("no tests found — `argus init` to get started.")
    return paths


# ---------------------------------------------------------------- roam ----


@main.command()
@click.argument("target")
@click.option("--minutes", type=float, default=None,
              help="Time budget in minutes (default: budgets.time_minutes from config).")
@click.option("--max-tokens", type=int, default=None,
              help="Token budget (ignored for ollama — it is local and free).")
@click.option("--no-regressions", is_flag=True,
              help="Skip generating regression test stubs for findings.")
@click.option("--adapter", "adapter_type", default="desktop-gui", show_default=True,
              help="Adapter to use: desktop-gui | cli | browser.")
@click.option("--memory/--no-memory", default=True, show_default=True,
              help="Persist explored paths across sessions for this target.")
def roam(target: str, minutes: Optional[float], max_tokens: Optional[int],
         no_regressions: bool, adapter_type: str, memory: bool) -> None:
    """Let the LLM free-roam TARGET to find bugs and write a report.

    Example:  argus roam "notepad.exe" --minutes 5
              argus roam "http://localhost:3000" --adapter browser
              argus roam "my-script.sh" --adapter cli
    """
    cfg = load_config()
    tracker = TokenTracker()
    try:
        provider = cfg.make_provider(tracker)
    except ProviderError as exc:
        _die(str(exc))

    from argus.adapters import AdapterError, create_adapter

    try:
        adapter = create_adapter(adapter_type)
    except AdapterError as exc:
        _die(str(exc))

    budget = cfg.make_budget(tracker, minutes, max_tokens)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    session_dir = cfg.argus_dir / "roam" / stamp
    memory_dir = cfg.argus_dir / "roam" / "memory" if memory else None

    console.print(
        f"[dim]Argus v{__version__} · provider:[/dim] [cyan]{provider.describe()}[/cyan] "
        f"[dim]· adapter:[/dim] {adapter_type} [dim]· budget:[/dim] {budget.describe()}"
    )
    if sys.platform == "win32" and adapter_type == "desktop-gui":
        inner = getattr(adapter, "inner", adapter)
        if inner.__class__.__name__ == "SafeWindowsGUIAdapter":
            console.print(
                "[green]✓[/green] safe semantic Windows input active — "
                "physical mouse/keyboard injection is disabled."
            )
        else:
            console.print(
                "[yellow]![/yellow] physical/legacy Windows input is active — roaming may "
                "move the host mouse, inject keyboard input, and change foreground focus."
            )

    from argus.engine.roam import roam as run_roam, roam_exit_code

    ks = cfg.make_knowledge_store()

    session = run_roam(
        target=target,
        provider=provider,
        adapter=adapter,
        budget=budget,
        session_dir=session_dir,
        on_event=lambda line: console.print(f"  [dim]{line}[/dim]"),
        generate_regressions=not no_regressions,
        memory_dir=memory_dir,
        knowledge_store=ks,
    )
    if ks is not None:
        ks.close()
    tracker.persist(cfg.project_dir)

    console.print(
        f"\n[bold]{len(session.findings)} finding(s)[/bold] · "
        f"{len(session.actions)} actions · "
        f"{session.tokens.get('total_tokens', 0)} tokens"
    )
    console.print(f"report: [cyan]{session_dir / 'report.md'}[/cyan]")
    sys.exit(roam_exit_code(session))


# ---------------------------------------------------------------- watch ----


@main.command()
@click.argument("test", required=False)
@click.option("--minutes", type=float, default=None)
@click.option("--max-tokens", type=int, default=None)
def watch(test: Optional[str], minutes: Optional[float], max_tokens: Optional[int]) -> None:
    """Re-run tests automatically whenever a .test.yaml file changes."""
    try:
        from watchdog.observers import Observer
        from watchdog.events import FileSystemEventHandler
    except ImportError:
        _die(
            "watchdog is required for `argus watch` — "
            "install with: pip install argus-app-testing[watch]"
        )

    cfg = load_config()

    class _Handler(FileSystemEventHandler):
        def on_modified(self, event):
            if event.src_path.endswith(".test.yaml"):
                console.print(f"\n[yellow]![/yellow] {event.src_path} changed — re-running…")
                _run_all(test, cfg, minutes, max_tokens)

    console.print(f"[dim]Watching[/dim] [bold]{cfg.argus_dir}[/bold] for changes…")
    console.print("[dim](press Ctrl-C to stop)[/dim]")
    _run_all(test, cfg, minutes, max_tokens)

    observer = Observer()
    observer.schedule(_Handler(), str(cfg.argus_dir), recursive=False)
    observer.start()
    try:
        while observer.is_alive():
            observer.join(timeout=1)
    except KeyboardInterrupt:
        observer.stop()
    observer.join()


def _run_all(test: Optional[str], cfg, minutes, max_tokens) -> None:
    from argus.adapters import AdapterError, create_adapter
    from argus.engine.runner import run_test

    paths = _resolve_tests(test, cfg.project_dir)
    tracker = TokenTracker()
    try:
        provider = cfg.make_provider(tracker)
    except ProviderError as exc:
        console.print(f"[red]✗[/red] {exc}")
        return
    for path in paths:
        try:
            spec = load_spec(path)
        except SpecError as exc:
            console.print(f"[red]✗[/red] {path.name}: {exc}")
            continue
        try:
            adapter = create_adapter(spec.adapter)
        except AdapterError as exc:
            console.print(f"[red]✗[/red] {path.name}: {exc}")
            continue
        budget = cfg.make_budget(tracker, minutes, max_tokens)
        result = run_test(
            spec, provider, adapter, budget, on_step=_print_step,
            warn=lambda m: console.print(f"[yellow]![/yellow] {m}"),
            project_dir=cfg.project_dir,
            verdict_policy=cfg.verdict_policy,
        )
        _save_result(result, cfg.project_dir)
        _print_summary(result)


# ---------------------------------------------------------------- serve ----


def _is_loopback_host(host: str) -> bool:
    import ipaddress

    if host.strip().lower() == "localhost":
        return True
    try:
        return ipaddress.ip_address(host.strip().strip("[]")).is_loopback
    except ValueError:
        return False


@main.command()
@click.option("--host", default="127.0.0.1", show_default=True)
@click.option("--port", default=5000, show_default=True)
@click.option("--allow-remote", is_flag=True,
              help="Allow binding a non-loopback --host (exposes the dashboard to the network).")
@click.option("--debug", is_flag=True, help="Verbose logging (never enables the Werkzeug debugger).")
def serve(host: str, port: int, allow_remote: bool, debug: bool) -> None:
    """Start the Argus web dashboard (requires Flask)."""
    import logging

    try:
        from argus.serve.app import create_app, new_access_token
    except ImportError:
        _die(
            "Flask is required for `argus serve` — "
            "install with: pip install argus-app-testing[serve]"
        )
    if not _is_loopback_host(host):
        if not allow_remote:
            _die(
                f"refusing to bind non-loopback host {host!r}: the dashboard can start "
                "programs on this machine. Use an SSH tunnel, or pass --allow-remote "
                "if you really mean to expose it."
            )
        console.print(
            f"[yellow]![/yellow] binding {host} exposes the dashboard to the network; "
            "anyone with the access token can start programs on this machine. "
            "Traffic is plain HTTP unless you put TLS in front of it."
        )
    if debug:
        logging.basicConfig(level=logging.DEBUG)
        logging.getLogger("werkzeug").setLevel(logging.DEBUG)
    cfg = load_config()
    token = new_access_token()
    app = create_app(cfg, access_token=token)
    url_host = f"[{host}]" if ":" in host and not host.startswith("[") else host
    console.print(
        f"[green]✓[/green] Argus dashboard at [cyan]http://{url_host}:{port}/?token={token}[/cyan]",
        soft_wrap=True,
    )
    console.print("[dim]open this link once; the token is not shown again.[/dim]")
    # SEC-04: never pass `debug`, and pin the debugger, reloader and .env loading off so
    # FLASK_DEBUG or a project .env file cannot turn the Werkzeug debugger back on.
    app.run(host=host, port=port, load_dotenv=False, use_debugger=False, use_reloader=False)


# ----------------------------------------------------------- providers ----


@main.command()
def providers() -> None:
    """Show the configured provider and check the connection + vision support."""
    cfg = load_config()
    tracker = TokenTracker()
    console.print(f"[dim]active provider:[/dim] [cyan]{cfg.provider.type}[/cyan] "
                  f"[dim]model:[/dim] [cyan]{cfg.provider.model}[/cyan]")
    try:
        provider = cfg.make_provider(tracker)
    except ProviderError as exc:
        _die(str(exc))
    with console.status("checking connection…"):
        status = provider.check_connection()
    glyph = "[green]✓[/green]" if status["ok"] else "[red]✗[/red]"
    console.print(f"{glyph} {status['detail']}")
    if status.get("ok") and not status.get("vision", True):
        console.print(
            "[yellow]![/yellow] this model cannot do any vision-related testing — "
            "Argus will use the accessibility tree only. "
            "For vision, pull a multimodal model (e.g. `ollama pull gemma3:4b`)."
        )
    sys.exit(0 if status["ok"] else 1)


# --------------------------------------------------------------- tokens ----


@main.command()
def tokens() -> None:
    """Show cumulative token usage for this project."""
    cfg = load_config()
    data = TokenTracker.load_persisted(cfg.project_dir)
    table = Table(show_header=False, box=None, pad_edge=False)
    table.add_row("prompt tokens", f"[bold]{data['prompt_tokens']:,}[/bold]")
    table.add_row("completion tokens", f"[bold]{data['completion_tokens']:,}[/bold]")
    table.add_row("total tokens", f"[bold]{data['total_tokens']:,}[/bold]")
    table.add_row("LLM calls", f"[bold]{data['calls']:,}[/bold]")
    console.print(table)


# --------------------------------------------------------------- report ----


@main.command()
@click.option("--limit", type=int, default=10, help="How many recent runs to show.")
def report(limit: int) -> None:
    """Show recent run history."""
    cfg = load_config()
    runs = load_runs(cfg.project_dir, limit)
    if not runs:
        console.print("[dim]No runs yet — `argus run` to get started.[/dim]")
        return
    table = Table(header_style="dim")
    table.add_column("test")
    table.add_column("status")
    table.add_column("steps", justify="right")
    table.add_column("duration", justify="right")
    table.add_column("tokens", justify="right")
    table.add_column("provider")
    for r in runs:
        status = r.get("status", "?")
        color = {"pass": "green", "fail": "red", "error": "orange3"}.get(status, "dim")
        steps = r.get("steps", [])
        passed = sum(1 for s in steps if s.get("status") == "pass")
        unproven = count_verdicts(steps).get("unproven", 0)
        table.add_row(
            r.get("test_file", "?"),
            f"[{color}]{status}[/{color}]",
            f"{passed}/{len(steps)}" + (f" ({unproven} unproven)" if unproven else ""),
            f"{r.get('duration_s', 0):.1f}s",
            str(r.get("tokens", {}).get("total_tokens", 0)),
            r.get("provider", "?"),
        )
    console.print(table)


# ------------------------------------------------------------------ gui ----


@main.command()
def gui() -> None:
    """Open the Argus desktop app."""
    try:
        from argus.gui.app import run_gui
    except ImportError:
        _die(
            "pywebview is required for the desktop app — "
            "install with: pip install argus-app-testing[gui]"
        )
    run_gui()


def _die(message: str) -> None:
    console.print(f"[red]✗[/red] {message}")
    sys.exit(2)


# --------------------------------------------------------- knowledge ----


@main.group()
def knowledge() -> None:
    """Manage the persistent knowledge graph and vector store."""


@knowledge.command("stats")
@click.option("--target", default=None, help="Filter to a specific target name.")
def knowledge_stats(target: Optional[str]) -> None:
    """Show knowledge graph statistics (states, transitions, bug nodes)."""
    cfg = load_config()
    ks = cfg.make_knowledge_store()
    if ks is None:
        console.print("[yellow]![/yellow] Knowledge store is disabled or unavailable.")
        return
    stats = ks.get_stats(target)
    ks.close()
    if not stats:
        console.print("[dim]No knowledge recorded yet.[/dim]")
        return
    table = Table(header_style="dim")
    table.add_column("target")
    table.add_column("states", justify="right")
    table.add_column("transitions", justify="right")
    table.add_column("bug nodes", justify="right")
    for tgt, s in stats.items():
        table.add_row(
            tgt,
            str(s.get("states", 0)),
            str(s.get("transitions", 0)),
            f"[red]{s.get('bug_nodes', 0)}[/red]" if s.get("bug_nodes") else "0",
        )
    console.print(table)


@knowledge.command("reset")
@click.argument("target")
@click.option("--yes", is_flag=True, help="Skip confirmation prompt.")
def knowledge_reset(target: str, yes: bool) -> None:
    """Delete all stored knowledge for TARGET."""
    if not yes:
        click.confirm(f"Delete all knowledge for '{target}'?", abort=True)
    cfg = load_config()
    ks = cfg.make_knowledge_store()
    if ks is None:
        console.print("[yellow]![/yellow] Knowledge store is disabled or unavailable.")
        return
    ks.clear_target(target)
    ks.close()
    console.print(f"[green]✓[/green] Knowledge cleared for '{target}'.")


@knowledge.command("export")
@click.argument("target")
@click.option("--out", default=None, help="Output file path (default: <target>.graph.json).")
def knowledge_export(target: str, out: Optional[str]) -> None:
    """Export the state graph for TARGET as JSON."""
    cfg = load_config()
    persist_dir = cfg.argus_dir / "knowledge"
    from argus.knowledge.fingerprint import target_key
    key = target_key(target)
    graph_path = persist_dir / f"{key}.graph.json"
    if not graph_path.exists():
        console.print(f"[red]✗[/red] No graph found for '{target}' at {graph_path}")
        sys.exit(1)
    dest = Path(out) if out else Path(f"{key}.graph.json")
    import shutil
    shutil.copy2(graph_path, dest)
    console.print(f"[green]✓[/green] Exported to {dest}")


@knowledge.group("docker")
def knowledge_docker() -> None:
    """Manage Docker-backed knowledge services (Qdrant)."""


@knowledge_docker.command("up")
def knowledge_docker_up() -> None:
    """Start argus-qdrant Docker container."""
    from argus.knowledge.storage import project_docker_manager
    cfg = load_config()
    try:
        with project_docker_manager(cfg.project_dir, create=True) as mgr:
            if not mgr.available():
                raise click.ClickException("Docker is not available on this system.")
            with console.status("Starting project Qdrant…"):
                url = mgr.ensure_qdrant()
    except (ValueError, OSError) as exc:
        raise click.ClickException("Could not verify project Docker storage. " + str(exc)) from None
    if url:
        console.print(f"[green]✓[/green] Qdrant running at {url}")
    else:
        console.print("[red]✗[/red] Failed to start Qdrant container.")
        sys.exit(1)


@knowledge_docker.command("down")
def knowledge_docker_down() -> None:
    """Stop argus-qdrant Docker container."""
    from argus.knowledge.storage import project_docker_manager
    from argus.knowledge.docker_manager import DockerManager
    cfg = load_config()
    try:
        with project_docker_manager(cfg.project_dir) as mgr:
            # Without project storage the project's Qdrant may still be running (its name is
            # project-derived), so the full stop still looks it up; it then fails closed.
            stopped = (mgr or DockerManager(cfg.argus_dir)).stop()
    except (ValueError, OSError) as exc:
        raise click.ClickException("Could not verify project Docker storage. " + str(exc)) from None
    if not stopped:
        console.print("[red]✗[/red] Could not confirm knowledge services stopped. Inspect Docker ownership and retry.")
        sys.exit(1)
    console.print("[green]✓[/green] Knowledge Docker services stopped.")


@knowledge_docker.command("status")
def knowledge_docker_status() -> None:
    """Show running state of knowledge Docker containers."""
    from argus.knowledge.storage import project_docker_manager
    from argus.knowledge.docker_manager import DockerManager
    cfg = load_config()
    try:
        with project_docker_manager(cfg.project_dir) as mgr:
            s = (mgr or DockerManager(cfg.argus_dir)).status()
    except (ValueError, OSError) as exc:
        raise click.ClickException("Could not verify project Docker storage. " + str(exc)) from None
    for name, running in s.items():
        if running is None:
            console.print(f"  [yellow]?[/yellow]  {name}: unknown — could not verify the container's "
                          "project ownership; inspect Docker resources")
            continue
        glyph = "[green]●[/green]" if running else "[dim]○[/dim]"
        state = "running" if running else "stopped"
        console.print(f"  {glyph}  {name}: {state}")


if __name__ == "__main__":
    main()
