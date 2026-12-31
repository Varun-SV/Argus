"""Read synthetic project history through the real desktop bridge and map."""

import json

import yaml

from tests import test_gui_browser

desktop_browser = test_gui_browser.desktop_browser


def enable_memory(project):
    config = project / ".argus" / "config.yaml"
    raw = yaml.safe_load(config.read_text())
    raw["knowledge"] = {"enabled": True, "type": "json"}
    config.write_text(yaml.safe_dump(raw))
    directory = project / ".argus" / "knowledge"
    directory.mkdir(exist_ok=True)
    return directory


def save_graph(project):
    folder = enable_memory(project)
    states = {
        "home": {"window_title": "Storefront", "visit_count": 4, "first_seen": 1672660800,
                 "last_seen": 1717502400},
        "cart": {"window_title": "Cart", "visit_count": 1, "first_seen": 1672747200},
        "pay": {"window_title": "Payment", "visit_count": 2, "first_seen": 1672833600},
        "help": {"window_title": "Contact us", "visit_count": 1},
    }
    graph = {"nodes": states, "edges": [
        ["home", "cart", "click 3", True], ["cart", "pay", "key enter", True],
        ["pay", "home", "navigate", True], ["cart", "cart", "type private-input", False],
        ["home", "help", "click 7", True],
    ]}
    (folder / "shop.graph.json").write_text(json.dumps(graph))
    (folder / "shop.states.ndjson").write_text(
        '{"state_id":"home","session_id":"first"}\n{"state_id":"home","session_id":"second"}\n')
    (folder / "shop.bugs.ndjson").write_text(json.dumps({
        "state_id": "pay", "title": "Coupon applied twice", "severity": "high", "timestamp": 1717416000,
    }))
    return folder


def open_map(page):
    page.locator('[data-nav="knowledge"]').click()
    dialog = page.get_by_role("dialog", name="Knowledge map")
    dialog.get_by_role("button", name="Refresh").wait_for()
    return dialog


def test_map_handles_cycles_keyboard_navigation_and_issue_details(desktop_browser):
    page, api, project = desktop_browser
    folder = save_graph(project)
    previous = {p: p.read_bytes() for p in folder.iterdir()}
    dialog = open_map(page)
    assert "2 sessions" in dialog.inner_text() and "private-input" not in dialog.inner_text()
    assert dialog.locator(".km-state").count() == 4
    details = dialog.get_by_role("region", name="State details")
    assert "2023" in details.inner_text() and "2024" in details.inner_text()
    dialog.get_by_role("button", name="Collapse Storefront").click()
    assert dialog.locator(".km-state").count() == 1
    page.keyboard.press("Space")
    assert dialog.locator(".km-state").count() == 4
    dialog.get_by_role("button", name="State 2 · Cart").click()
    assert "Type text" in details.inner_text() and "Failed" in details.inner_text()
    assert "Not recorded" in details.inner_text()
    details.get_by_role("button", name="Payment").click()
    details.get_by_text("Coupon applied twice").wait_for()
    assert "high" in details.inner_text()
    details.get_by_role("button", name="Storefront").click()
    details.get_by_role("heading", name="Storefront").wait_for()
    assert {p: p.read_bytes() for p in folder.iterdir()} == previous
    assert not api._jobs and not page.evaluate("state.conv.msgs.length")


def test_knowledge_search_filters_timeline_and_multiple_targets(desktop_browser):
    page, _, project = desktop_browser
    folder = save_graph(project)
    (folder / "writer.graph.json").write_text(json.dumps({
        "nodes": [{"id": "document", "window_title": "Blank page", "bug_found": True}], "links": [],
    }))
    dialog = open_map(page)
    search = dialog.get_by_role("searchbox", name="Search knowledge")
    details = dialog.get_by_role("region", name="State details")
    search.fill("coupon")
    details.get_by_role("heading", name="Payment").wait_for()
    search.fill("press enter")
    details.get_by_role("heading", name="Cart").wait_for()
    search.fill("nonexistent")
    dialog.get_by_role("button", name="Clear filters").click()
    dialog.get_by_role("button", name="Timeline").click()
    assert "8 visits" in dialog.locator(".km-counts").inner_text()
    assert dialog.locator(".km-timeline time").count() == 3
    assert dialog.locator(".km-timeline time").first.get_attribute("datetime") == "2023-01-02T12:00:00.000Z"
    assert dialog.locator(".km-visits span").evaluate_all("bars => bars.map(b => b.style.width)") == [
        "100%", "25%", "50%", "25%"]
    choices = dialog.get_by_role("combobox", name="Filter states")
    choices.select_option("issues")
    assert dialog.locator(".km-state").count() == 1
    choices.select_option("repeat")
    assert dialog.locator(".km-state strong").all_text_contents() == ["Storefront", "Payment"]
    assert dialog.locator(".km-visits span").last.evaluate("bar => bar.style.width") == "50%"
    assert "2023" in dialog.locator(".km-timeline").inner_text()
    dialog.get_by_role("combobox", name="Saved target").select_option("writer")
    details.get_by_role("heading", name="Blank page").wait_for()
    assert "visits" not in dialog.locator(".km-counts").inner_text()
    assert "No issue details" in details.inner_text() and "Payment" not in dialog.inner_text()
    page.set_viewport_size({"width": 780, "height": 620})
    assert dialog.locator(".knowledge-map").evaluate("e => e.scrollWidth <= e.clientWidth")


def test_disabled_empty_and_unreadable_memory_can_be_refreshed(desktop_browser):
    page, _, project = desktop_browser
    dialog = open_map(page)
    dialog.get_by_text("Project memory is disabled", exact=False).wait_for()
    folder = enable_memory(project)
    refresh = dialog.get_by_role("button", name="Refresh")
    refresh.click()
    dialog.get_by_role("heading", name="No saved screens yet").wait_for()
    (folder / "shop.graph.json").write_text("not valid")
    refresh.click()
    dialog.get_by_role("heading", name="Map unavailable").wait_for()
    save_graph(project)
    refresh.click()
    dialog.get_by_role("heading", name="Storefront").wait_for()


def test_chat_summary_still_offers_export_reset_and_map(desktop_browser):
    page, _, project = desktop_browser
    save_graph(project)
    page.locator("#input").fill("/knowledge shop")
    page.locator("#input").press("Enter")
    card = page.locator(".know")
    card.get_by_role("button", name="View map").click()
    page.get_by_role("heading", name="Storefront").wait_for()
    page.locator("#workspace-close").click()
    assert card.get_by_role("button", name="Reset", exact=True).is_enabled()
    card.get_by_role("button", name="Export", exact=True).click()
    page.get_by_text("Exported the state graph for shop", exact=False).wait_for()


def test_natural_request_shows_detached_issues_without_saving_them_to_chat(desktop_browser):
    page, api, project = desktop_browser
    folder = enable_memory(project)
    (folder / "shop.bugs.ndjson").write_text(json.dumps({
        "state_id": "missing", "severity": "low", "title": "Expired coupon still visible",
    }))
    page.locator("#input").fill("What have you learned over time?")
    page.locator("#input").press("Enter")
    dialog = page.get_by_role("dialog", name="Knowledge map")
    dialog.get_by_text("Expired coupon still visible", exact=True).wait_for()
    page.locator("#workspace-close").click()
    assert page.evaluate("flushConversations()")["ok"]
    assert "Expired coupon" not in json.dumps(api.load_conversations())
