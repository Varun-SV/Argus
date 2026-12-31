"""``argus fleet`` — watch the tests on several PCs from one of them."""
from __future__ import annotations

import sys
import threading
import time
from pathlib import Path
from typing import Optional

import click
from rich.console import Console
from rich.markup import escape
from rich.table import Table

from argus.local_state import LeaseHeld, clean_text, read_json

from .channel import DEFAULT_PORT, FleetChannelError
from .control_center import ControlCenter
from .enrollment import FleetEnrollmentError
from .host import FleetHost
from .node_agent import Membership, NodeAgent, join, leave
from .observer import FleetObserver

console = Console(highlight=False)

_PC_STATE = {"online": "[green]online[/green]", "attention": "[yellow]online[/yellow]", "offline": "[red]offline[/red]"}
_RUN_STATE = {"running": "[cyan]running[/cyan]", "finishing": "[cyan]finishing[/cyan]",
              "passed": "[green]passed[/green]", "failed": "[red]failed[/red]", "error": "[red]error[/red]",
              "cancelled": "cancelled", "interrupted": "[yellow]interrupted[/yellow]",
              "unknown": "[yellow]no contact[/yellow]"}
_AGENT_STATE = {"connected": "[green]connected[/green]", "connecting": "[yellow]trying to connect[/yellow]",
                "blocked": "[red]stopped, wrong Argus answered[/red]",
                "removed": "[red]removed by the other PC[/red]", "stopped": "not reporting right now"}


@click.group("fleet")
def fleet() -> None:
    """Watch the tests on several PCs from one Argus.

    \b
    On the PC you watch from:   argus fleet start
                                argus fleet add      (prints a join code)
    On each other PC:           argus fleet join     (asks for the code)

    Watching is read-only: no PC can start, stop or change tests on another.
    """


def _fail(message: object) -> None:
    console.print(f"[red]✗[/red] {escape(str(message))}")
    sys.exit(2)


# ------------------------------------------------------- the PC that watches


@fleet.command()
@click.option("--port", type=click.IntRange(1, 65535), default=None,
              help=f"Port the other PCs connect to (default {DEFAULT_PORT}, or the last one used).")
@click.option("--host", default="0.0.0.0", show_default=True, help="Network address to listen on.")
@click.option("--open/--no-open", "open_page", default=True, help="Open the page in your browser.")
def start(port: Optional[int], host: str, open_page: bool) -> None:
    """Watch from this PC. Keeps running until you press Ctrl+C."""
    this = FleetHost()
    try:
        center = this.watch(host=host, port=port)
    except (FleetChannelError, OSError) as exc:
        _fail(exc)
    console.print(f"[green]✓[/green] Watching on [bold]{escape(center.name)}[/bold], port {center.port}")
    console.print(f"  all your PCs: [cyan]{this.view_url}[/cyan]", soft_wrap=True)
    console.print("  add a PC: run [bold]argus fleet add[/bold] in another terminal")
    if this.agent is None and (member := Membership.load()) is not None and not member.is_self:
        console.print(f"[yellow]![/yellow] This PC reports to {escape(str(member.record.get('control_center_name')))}, "
                      "so its own tests are shown there and not here.")
    console.print("[dim]  If Windows asks, allow Argus on private networks only. Ctrl+C stops watching.[/dim]")
    if open_page:
        click.launch(this.view_url)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        console.print("\nStopped watching. Tests on the other PCs carry on.")
    finally:
        this.stop()


@fleet.command()
@click.option("--address", "addresses", multiple=True, metavar="IP_OR_NAME",
              help="Address the other PC should use for this one. Repeatable; found automatically if left out.")
@click.option("--minutes", type=click.FloatRange(1, 1440), default=10, show_default=True,
              help="How long the code works.")
def add(addresses: tuple[str, ...], minutes: float) -> None:
    """Print a code that lets one more PC join."""
    if not ControlCenter.is_running():
        _fail("This PC isn't watching yet. Run `argus fleet start` first and leave it open.")
    center = ControlCenter()
    code, expires_at = center.issue_join_code(addresses=addresses or None, ttl_seconds=minutes * 60)
    console.print("On the other PC, run [bold]argus fleet join[/bold] and paste this code:\n")
    click.echo(code)
    console.print(f"\n[dim]It works once, until {time.strftime('%H:%M', time.localtime(expires_at))}. "
                  "Anyone who has it can add a PC, so share it privately.[/dim]")


@fleet.command()
def status() -> None:
    """Show your PCs, the tests running on them, and the latest results."""
    member = Membership.load()
    if member is not None and member.active and not member.is_self:
        stored = read_json(member.directory / "status.json") or {}
        state = str(stored.get("state") or "stopped")
        if state in ("connected", "connecting") and not NodeAgent.is_running(member):
            state = "stopped"
        console.print(f"This PC reports to [bold]{escape(str(member.record.get('control_center_name')))}[/bold]: "
                      f"{_AGENT_STATE.get(state, state)}, sharing "
                      f"{'details' if member.shares_details else 'progress only'}")
        if state == "stopped":
            console.print("  start it again with [bold]argus fleet connect[/bold]")
        elif stored.get("detail") and state != "connected":
            console.print(f"  [dim]{escape(clean_text(stored['detail'], 300))}[/dim]")
    if not ControlCenter.exists():
        if member is None:
            console.print("This PC isn't watching others and hasn't joined one that does. "
                          "See [bold]argus fleet --help[/bold].")
        return
    if not ControlCenter.is_running():
        console.print("[yellow]![/yellow] Watching is off, so this may be old. Run [bold]argus fleet start[/bold].")
    _print_overview(FleetObserver().overview())


def _print_overview(view: dict) -> None:
    pcs = Table(header_style="dim")
    for column in ("PC", "state", "system", "running", "last seen"):
        pcs.add_column(column)
    for pc in view["pcs"]:
        state = _PC_STATE[pc["state"]]
        if pc["conditions"]:
            state += f" ({escape(', '.join(pc['conditions']))})"
        pcs.add_row(escape(pc["name"]) + (" [dim](this PC)[/dim]" if pc["here"] else ""), state, escape(pc["os"]), str(len(pc["running"])),
                    _ago(view["at"] - pc["last_seen"]) if pc["last_seen"] else "never")
    console.print(pcs)
    if not view["runs"]:
        console.print("[dim]No tests reported yet. Anything you run with Argus on these PCs shows up here.[/dim]")
        return
    runs = Table(header_style="dim")
    for column in ("test", "PC", "state", "steps", "findings", "time"):
        runs.add_column(column)
    for run in view["runs"][:20]:
        runs.add_row(escape(run["name"]), escape(run["pc_name"]), _RUN_STATE.get(run["state"], run["state"]),
                     f"{run['steps_done']}/{run['steps_total']}", str(run["findings"]), _duration(run["elapsed"]))
    console.print(runs)


@fleet.command()
@click.argument("pc")
@click.option("--yes", is_flag=True, help="Skip the confirmation.")
def remove(pc: str, yes: bool) -> None:
    """Stop watching PC and delete the copies of its results kept here."""
    if not ControlCenter.exists():
        _fail("This PC isn't watching others.")
    matches = [item for item in FleetObserver().overview()["pcs"]
               if pc.casefold() == item["name"].casefold() or pc == item["id"]]
    if not matches:
        _fail(f"No PC called {pc!r}. `argus fleet status` lists them.")
    if len(matches) > 1:
        _fail("Several PCs have that name. Use one of these instead: " + ", ".join(m["id"] for m in matches))
    if not yes:
        click.confirm(f"Remove {matches[0]['name']}? Its own results stay on that PC.", abort=True)
    try:
        ControlCenter().remove_node(matches[0]["id"])
    except FleetEnrollmentError as exc:
        _fail(exc)
    console.print(f"[green]✓[/green] Removed {escape(matches[0]['name'])}. It needs a new code to join again.")


# ------------------------------------------------------ the PCs being watched


@fleet.command("join")
@click.option("--stdin", "from_stdin", is_flag=True, help="Read the code from standard input.")
@click.option("--code-file", type=click.Path(exists=True, dir_okay=False, path_type=Path),
              help="Read the code from a file.")
@click.option("--name", default="", help="What to call this PC (default: its computer name).")
@click.option("--share", type=click.Choice(["progress", "details"]), default=None,
              help="progress: test names, step counts, results. details: also step text, error text and live "
                   "pictures of browser pages and Capsules.")
@click.option("--connect/--no-connect", "stay", default=True, help="Start reporting right away.")
def join_command(from_stdin: bool, code_file: Optional[Path], name: str, share: Optional[str], stay: bool) -> None:
    """Let another PC watch the tests on this one."""
    if from_stdin and code_file is not None:
        raise click.UsageError("choose either --stdin or --code-file")
    if from_stdin:
        code = sys.stdin.read()
    elif code_file is not None:
        code = code_file.read_text(encoding="utf-8", errors="replace")
    else:
        code = click.prompt("Join code (from `argus fleet add` on the other PC)", hide_input=True)
    if share is None:
        interactive = not from_stdin and sys.stdin.isatty()
        share = "details" if interactive and click.confirm(
            "Also share step text, error text and live pictures of the app under test? "
            "(Never this PC's own desktop.)", default=False) else "progress"
    try:
        member = join(code, name=name, share_details=share == "details")
    except (FleetChannelError, OSError) as exc:
        _fail(exc)
    console.print(f"[green]✓[/green] {escape(member.record['name'])} now reports to "
                  f"[bold]{escape(str(member.record['control_center_name']))}[/bold], sharing "
                  f"{'details' if share == 'details' else 'progress only'}")
    if stay:
        _report_until_stopped(member)
    else:
        console.print("  start reporting with [bold]argus fleet connect[/bold]")


@fleet.command()
def connect() -> None:
    """Report this PC's tests to the Argus it joined. Keeps running until Ctrl+C."""
    member = Membership.load()
    if member is None or not member.active:
        _fail("This PC hasn't joined another one yet. Run `argus fleet join`.")
    _report_until_stopped(member)


def _report_until_stopped(member: Membership) -> None:
    try:
        agent = NodeAgent(member)
    except LeaseHeld:
        console.print("  another Argus on this PC is already reporting, so there's nothing left to do")
        return
    except (FleetChannelError, OSError) as exc:
        _fail(exc)
    console.print("[dim]Tests you run with Argus on this PC are reported while this stays open. "
                  "Ctrl+C stops reporting.[/dim]")
    agent.start()
    shown = None
    try:
        while not agent.finished:
            if (agent.state, agent.detail) != shown:
                shown = (agent.state, agent.detail)
                detail = f" [dim]{escape(agent.detail)}[/dim]" if agent.detail else ""
                console.print(f"  {_AGENT_STATE.get(agent.state, agent.state)}{detail}")
            time.sleep(0.5)
    except KeyboardInterrupt:
        console.print("\nStopped reporting. `argus fleet connect` starts it again.")
    finally:
        agent.stop()
    if agent.state == "removed":
        _fail("The other PC removed this one. Join again with a new code.")


@fleet.command()
@click.argument("level", type=click.Choice(["progress", "details"]))
def share(level: str) -> None:
    """Choose what this PC shares: progress only, or details and live pictures too."""
    member = Membership.load()
    if member is None or not member.active:
        _fail("This PC hasn't joined another one yet. Run `argus fleet join`.")
    member.share_details(level == "details")
    console.print("[green]✓[/green] " + (
        "Sharing details. Tests that start from now on include step text and live pictures."
        if level == "details" else
        "Sharing progress only. Details already sent are deleted on the other PC at the next contact."))


@fleet.command("leave")
@click.option("--yes", is_flag=True, help="Skip the confirmation.")
def leave_command(yes: bool) -> None:
    """Stop letting the other PC watch this one."""
    member = Membership.load()
    if member is None or member.is_self:
        _fail("This PC hasn't joined another one.")
    if not yes:
        click.confirm(f"Stop reporting to {member.record.get('control_center_name')}?", abort=True)
    if leave():
        console.print("[green]✓[/green] Left. The other PC deleted its copies of this one's results.")
    else:
        console.print("[yellow]![/yellow] Left, but the other PC didn't answer. Remove this PC there with "
                      "[bold]argus fleet remove[/bold].")


def _ago(seconds: float) -> str:
    return "just now" if seconds < 15 else _duration(seconds) + " ago"


def _duration(seconds: float) -> str:
    seconds = int(max(0, seconds))
    if seconds < 60:
        return f"{seconds}s"
    if seconds < 3600:
        return f"{seconds // 60}m {seconds % 60:02d}s"
    if seconds < 86400:
        return f"{seconds // 3600}h {seconds % 3600 // 60:02d}m"
    return f"{seconds // 86400}d"
