//! The browser part with a real browser and pages of its own.
//!
//! Without a browser there is nothing to test. `ARGUS_TEST_BROWSER` names one, and then it has
//! to be there. CI sets it to `installed` where its computers have one.
#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use argus_adapters::browser::Browser;
use argus_adapters::{Adapter, AdapterError, Observation};
use argus_core::actions::Action;
use argus_core::stop::Stop;
use serde_json::{Value, json};

/// Pages for the browser. Each has an address on this computer.
#[derive(Debug, Clone)]
struct Site {
    address: String,
    pages: Arc<Mutex<HashMap<String, String>>>,
    visits: Arc<Mutex<Vec<String>>>,
}

impl Site {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            pages: Arc::default(),
            visits: Arc::default(),
        };
        let server = site.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let server = server.clone();
                std::thread::spawn(move || server.answer(stream));
            }
        });
        site
    }

    fn answer(&self, stream: std::net::TcpStream) {
        let mut reader = BufReader::new(stream);
        let mut first = String::new();
        let _ = reader.read_line(&mut first);
        let mut line = String::new();
        while reader.read_line(&mut line).is_ok_and(|length| length > 2) {
            line.clear();
        }
        let Some(path) = first.split(' ').nth(1).map(str::to_owned) else {
            return;
        };
        self.visits.lock().unwrap().push(path.clone());
        if path == "/slow" {
            std::thread::sleep(Duration::from_millis(1500));
        }
        let page = self.pages.lock().unwrap().get(&path).cloned();
        let mut stream = reader.into_inner();
        if path == "/endless" {
            let head = "HTTP/1.1 200 \r\ncontent-type: text/html; charset=utf-8\r\n\r\n";
            let _ = stream.write_all((head.to_owned() + &page.unwrap()).as_bytes());
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let (status, page) = page.map_or((404, "<title>Nothing</title>".to_owned()), |page| {
            (200, page)
        });
        let head = format!(
            "HTTP/1.1 {status} \r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\
             connection: close\r\n\r\n",
            page.len()
        );
        let _ = stream.write_all((head + &page).as_bytes());
    }

    fn page(&self, path: &str, page: &str) -> String {
        let page = format!("<!doctype html>{page}");
        self.pages.lock().unwrap().insert(path.to_owned(), page);
        format!("{}{path}", self.address)
    }
}

/// The browser for these tests. `None` if there is none and nobody asked for one.
fn program() -> Option<PathBuf> {
    match std::env::var("ARGUS_TEST_BROWSER")
        .unwrap_or_default()
        .as_str()
    {
        name @ ("" | "installed") => {
            let found = Browser::installed();
            assert!(
                found.is_some() || name.is_empty(),
                "no browser is installed"
            );
            found
        }
        path => Some(PathBuf::from(path)),
    }
}

/// Root has no walls in Linux, so the browser can't build any.
fn browser(program: &Path) -> Browser {
    let browser = Browser::default().with_program(program);
    let is_root = cfg!(target_os = "linux") && std::fs::read("/etc/shadow").is_ok();
    if is_root {
        browser.without_sandbox()
    } else {
        browser
    }
}

fn open(address: &str) -> Option<Browser> {
    let mut browser = browser(&program()?);
    browser.launch(address, &Stop::default()).unwrap();
    Some(browser)
}

/// What came of it, in words.
fn act(browser: &mut Browser, action: &Value) -> Result<String, String> {
    let action = Action::from_model(action).unwrap();
    let done = browser.check(&action);
    let done = done.and_then(|()| browser.reach(&action));
    let done = done.and_then(|()| browser.act(&action, &Stop::default()));
    done.map_err(|error| error.to_string())
}

fn look(browser: &mut Browser) -> Observation {
    browser.observe(false).unwrap()
}

/// The number of an element, as its kind and name say.
fn id(seen: &Observation, element: &str) -> i64 {
    let (kind, name) = element.split_once(':').unwrap();
    let found = seen
        .elements
        .iter()
        .find(|element| element.kind == kind && (element.name == name || element.hint == name));
    found
        .unwrap_or_else(|| panic!("{element}: {:#?}", seen.elements))
        .id
}

const FORM: &str = "<title>fx</title><h1>Title</h1>\
                    <input id='q' aria-label='query'><button id='go' \
                    onclick='document.title = document.getElementById(\"q\").value'>Go</button>";

#[test]
fn a_text_goes_into_the_field_that_was_seen() {
    let site = Site::new();
    let Some(mut browser) = open(&site.page("/", FORM)) else {
        return;
    };
    let seen = look(&mut browser);
    assert_eq!(seen.title, "fx");
    assert_eq!(
        seen.address.as_deref(),
        Some(&*format!("{}/", site.address))
    );
    let listed: Vec<_> = seen
        .elements
        .iter()
        .map(|e| (e.id, &*e.kind, &*e.name))
        .collect();
    assert_eq!(
        listed,
        [
            (0, "h1", "Title"),
            (1, "input", "query"),
            (2, "button", "Go")
        ]
    );
    let typed = json!({"action": "type", "element_id": 1, "text": "hello"});
    assert_eq!(
        act(&mut browser, &typed).unwrap(),
        "filled element 1 with 'hello'"
    );
    let click = json!({"action": "click", "element_id": 2});
    assert_eq!(act(&mut browser, &click).unwrap(), "clicked element 2");
    let seen = browser.observe(true).unwrap();
    assert_eq!(seen.title, "hello");
    assert!(seen.picture.unwrap().starts_with(b"\x89PNG"));
    // People elsewhere get a small one.
    let live = browser.live_picture().unwrap();
    assert!(live.starts_with(b"\xff\xd8\xff") && live.len() < 512 * 1024);
    assert!(
        seen.elements[1]
            .to_string()
            .contains("\"query\" (filled) @(")
    );
    browser.close().unwrap();
    browser.close().unwrap();
    assert!(browser.live_picture().is_none());
}

/// An action never reaches another element than the one that was seen (ACT-02).
#[test]
fn what_was_replaced_is_stale() {
    let site = Site::new();
    let page = "<input id='q' aria-label='query'><button onclick='\
                const other = document.createElement(\"input\"); other.id = \"q\"; \
                other.ariaLabel = \"query\"; document.getElementById(\"q\").replaceWith(other); \
                other.focus()'>Replace</button><a href='/next'>Next</a>";
    site.page("/next", "<title>next</title><p>other page</p>");
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let old = id(&seen, "input:query");
    let click = |element: i64| json!({"action": "click", "element_id": element});
    act(&mut browser, &click(id(&seen, "button:Replace"))).unwrap();
    let typed = |element: i64| json!({"action": "type", "element_id": element, "text": "hello"});
    let problem = act(&mut browser, &typed(old)).unwrap_err();
    assert!(problem.contains("is stale"), "{problem}");
    let seen = look(&mut browser);
    assert_eq!(seen.elements[0].state, "");
    act(&mut browser, &typed(id(&seen, "input:query"))).unwrap();
    for element in [-1, 99] {
        let problem = act(&mut browser, &click(element)).unwrap_err();
        assert!(
            problem.contains("is not in the current observation"),
            "{problem}"
        );
    }
    act(&mut browser, &click(id(&seen, "a:Next"))).unwrap();
    assert_eq!(look(&mut browser).title, "next");
    let seen = look(&mut browser);
    assert_eq!(seen.page_text.as_deref(), Some("other page"));
    let problem = act(&mut browser, &click(old)).unwrap_err();
    assert!(
        problem.contains("is not in the current observation"),
        "{problem}"
    );
}

#[test]
fn what_cannot_take_a_text_is_left_alone() {
    let site = Site::new();
    let page = "<input aria-label='hidden' style='display:none'>\
                <input aria-label='off' disabled><input aria-label='ro' readonly>\
                <input aria-label='box' type='checkbox'><button>Go</button>\
                <div aria-disabled='true'><button>Later</button></div>\
                <input aria-label='focus' autofocus>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    assert!(seen.elements.iter().all(|element| element.name != "hidden"));
    assert!(!seen.elements[0].enabled && seen.elements[1].enabled);
    for (element, answer) in [
        ("input:off", "it is disabled"),
        ("input:ro", "(input[type=text]) is not editable"),
        ("input:box", "(input[type=checkbox]) is not editable"),
        ("button:Go", "(button) is not editable"),
    ] {
        let action = json!({"action": "type", "element_id": id(&seen, element), "text": "zz"});
        let action = Action::from_model(&action).unwrap();
        let Err(AdapterError::Refused(problem)) = browser.reach(&action) else {
            panic!("{element}");
        };
        assert!(problem.contains(answer), "{problem}");
    }
    let click = json!({"action": "click", "element_id": id(&seen, "button:Later")});
    let problem = act(&mut browser, &click).unwrap_err();
    assert!(problem.contains("it is disabled"), "{problem}");
    let seen = look(&mut browser);
    assert!(
        seen.elements
            .iter()
            .all(|element| !element.state.contains("filled"))
    );
}

/// A field that has something else than was typed is a failure (ACT-06).
#[test]
fn what_was_typed_is_read_back() {
    let site = Site::new();
    let page = "<input aria-label='short' maxlength='3'>\
                <input aria-label='pw' type='password' maxlength='4'>\
                <input aria-label='pw2' type='password'><textarea aria-label='long'>old</textarea>\
                <div aria-label='editor' contenteditable='true'>old text</div>\
                <input aria-label='day' type='date'><input aria-label='paint' type='color'>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let mut fill = |element: &str, text: &str| {
        let action = json!({"action": "type", "element_id": id(&seen, element), "text": text});
        act(&mut browser, &action)
    };
    let problem = fill("input:short", "hello").unwrap_err();
    assert!(
        problem.contains("typed 'hello', and it holds 'hel'"),
        "{problem}"
    );
    for (element, answer) in [
        (
            "input:pw",
            Err(
                "element 1 (password field) did not take the text as it was typed (it isn't shown)",
            ),
        ),
        (
            "input:pw2",
            Ok("filled element 2 (password field) with 8 characters"),
        ),
    ] {
        let done = fill(element, "hunter22");
        assert_eq!(done.as_deref().map_err(|error| &**error), answer);
    }
    assert!(fill("textarea:long", "two\nlines").is_ok());
    assert!(fill("textarea:long", "").is_ok());
    for text in ["a note", "note\n", "a\u{a0}b", ""] {
        assert!(fill("div:old text", text).is_ok(), "{text:?}");
    }
    assert!(fill("input:day", "2027-01-31").is_ok());
    let problem = fill("input:day", "tomorrow").unwrap_err();
    assert!(
        problem.contains("typed 'tomorrow', and it holds ''"),
        "{problem}"
    );
    assert!(fill("input:paint", "#FF0000").is_ok());
}

/// What a page shows, read as in the Python version (`argus/adapters/page_text.py`).
#[test]
fn all_shown_text_is_read_and_no_other() {
    let case = include_str!("../../../tests/golden/pages/text.json");
    let case: Value = serde_json::from_str(case).unwrap();
    let text = |name: &str| case[name].as_str().unwrap();
    let texts = |name: &str| {
        let texts = case[name].as_array().unwrap().iter();
        texts
            .map(|text| text.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (shown, hidden) = (texts("shown"), texts("hidden"));
    let shadow = format!(
        "<script>{{ const root = document.getElementById('host').attachShadow({{mode: 'open'}});\
         root.innerHTML = {};\
         root.getElementById('inner').attachShadow({{mode: 'open'}}).textContent = 'Deeper'; }}</script>",
        case["shadow"]
    );
    let site = Site::new();
    let address = site.page("/", &[text("page"), &shadow].concat());
    let Some(mut browser) = open(&address) else {
        return;
    };
    let seen = look(&mut browser);
    for wanted in &shown {
        assert!(seen.has_text(wanted), "{wanted:?} is missing in {seen:#?}");
    }
    for unwanted in &hidden {
        assert!(!seen.has_text(unwanted), "{unwanted:?} is in {seen:#?}");
    }
    assert!(seen.elements.len() > 150 && !seen.is_cut);

    for (number, (style, text)) in [
        ("", "At the top\nFar below"),
        ("html { overflow: hidden }", "At the top"),
        ("body { overflow: hidden }", "At the top"),
        ("body { display: none }", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let page = format!(
            "<style>{style}</style><p>At the top</p><p style='margin-top: 3000px'>Far below</p>"
        );
        let address = site.page(&format!("/{number}"), &page);
        act(&mut browser, &json!({"action": "navigate", "url": address})).unwrap();
        assert_eq!(
            look(&mut browser).page_text.as_deref(),
            Some(text),
            "{style}"
        );
    }
}

/// The name of an element that the page hides proves nothing (ARG-33).
#[test]
fn hidden_elements_say_nothing() {
    let site = Site::new();
    let page = "<div role='alert' style='display:none'>Payment failed</div>\
                <a href='#' style='visibility:hidden'>Invisible</a>\
                <button style='opacity:0'>See-through</button>\
                <h2 style='position:absolute; left:-900px; width:200px'>Out of reach</h2>\
                <div style='height:0; overflow:hidden'><button>Folded</button></div>\
                <button>Pay <span style='display:none'>later</span><b>now</b></button>\
                <label for='mail' style='display:none'>Secret label</label>\
                <input id='mail' title='Your address'>\
                <label for='name'>Full name</label><input id='name'>\
                <input type='search' placeholder='Search here'>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let listed: Vec<String> = seen.elements.iter().map(ToString::to_string).collect();
    let listed: Vec<&str> = listed
        .iter()
        .map(|text| text.split(" @(").next().unwrap())
        .collect();
    assert_eq!(
        listed,
        [
            "[0] button \"Pay now\"",
            "[1] input \"Your address\"",
            "[2] input \"Full name\"",
            "[3] input \"Search here\" (search)",
        ]
    );
    for hidden in [
        "Payment failed",
        "Invisible",
        "See-through",
        "Out of reach",
        "Folded",
        "later",
        "Secret",
        "Your address",
    ] {
        assert!(!seen.has_text(hidden), "{hidden}");
    }
    assert!(seen.has_text("Pay now") && seen.has_text("Full name"));
}

/// A check must not take what Argus leaves out for what isn't there.
#[test]
fn a_page_with_too_much_says_so() {
    let site = Site::new();
    let Some(mut browser) = open(&site.page("/", &"<button>x</button>".repeat(5001))) else {
        return;
    };
    let seen = look(&mut browser);
    assert!(seen.elements.len() == 5000 && seen.is_cut);
    let long = site.page("/long", &"<p>Ten chars.</p>".repeat(100_000));
    act(&mut browser, &json!({"action": "navigate", "url": long})).unwrap();
    assert!(look(&mut browser).is_cut);
    // What others are inside of says it all again.
    let deep = format!(
        "{}{}",
        "<div role=main>".repeat(8),
        "Ten chars. ".repeat(80_000)
    );
    let deep = site.page("/deep", &deep);
    act(&mut browser, &json!({"action": "navigate", "url": deep})).unwrap();
    let seen = look(&mut browser);
    assert!(seen.elements.len() == 8 && seen.is_cut);
    // The last ones have no room, and no name that looks like a whole one.
    let names = seen.elements.iter().map(|element| element.name.len());
    let mut names: Vec<_> = names.collect();
    names.sort_unstable();
    assert_eq!(names, [[0; 3].as_slice(), &[879_999; 5]].concat());
    // One that is only read in part has no name either.
    let text = "<button title=Whole><span>Prefix</span><span>Suffix</span></button>";
    let part = format!("<p>{}</p>{text}", "x".repeat(999_995));
    let part = site.page("/part", &part);
    act(&mut browser, &json!({"action": "navigate", "url": part})).unwrap();
    let seen = look(&mut browser);
    let [button] = seen.elements.as_slice() else {
        panic!("{:#?}", seen.elements);
    };
    assert!(seen.is_cut);
    assert_eq!((button.name.as_str(), button.hint.as_str()), ("", "Whole"));
}

/// A check for what isn't there must see all of a name, and all that a field holds.
#[test]
fn long_ones_are_complete() {
    let site = Site::new();
    let (name, value) = ("word ".repeat(600), "x".repeat(30_000));
    let page = format!(
        "<button aria-label='{name}Delete'><svg></svg></button><textarea>{value}!</textarea>\
         <label role='note'>Description</label>"
    );
    let Some(mut browser) = open(&site.page("/", &page)) else {
        return;
    };
    let seen = look(&mut browser);
    assert!(!seen.is_cut);
    let [button, field, label] = seen.elements.as_slice() else {
        panic!("{:#?}", seen.elements);
    };
    assert!(button.name.ends_with(" Delete"));
    assert_eq!(field.value, Some(format!("{value}!")));
    assert_eq!(label.name, "Description");
}

/// Checks ask for the state of a field. A model never sees what one holds.
#[test]
fn fields_say_what_they_hold() {
    let site = Site::new();
    let long = "word ".repeat(40);
    let page = format!(
        "<label>Mail <input value='me@home.test'></label>\
         <label>Word <input type='password' value='secret'></label>\
         <label>Shown <input autocomplete='current-password' value='secret'></label>\
         <label>Notes <textarea>One\nTwo</textarea></label>\
         <label>Size <select multiple><option selected>Small</option><option selected>Extra\
         \u{20} large</option></select></label>\
         <label>Color <select><option>Red</option><option>Blue</option></select> of it</label>\
         <label>News <input type='checkbox' checked></label>\
         <label>Some <input type='checkbox' id='some'></label>\
         <div role='switch' aria-checked='true' aria-label='Dark' style='height:9px'></div>\
         <div contenteditable='true' aria-label='Editor'>Bold&nbsp;text<br></div>\
         <fieldset aria-disabled='true' style='border:0'><button>Later</button></fieldset>\
         <input type='checkbox' id='hidden' style='display:none' checked disabled>\
         <label for='hidden'>Drawn</label><button>{long}end</button>\
         <script>some.indeterminate = true</script>"
    );
    let Some(mut browser) = open(&site.page("/", &page)) else {
        return;
    };
    let seen = look(&mut browser);
    let of = |name: &str| {
        let named = |element: &&argus_adapters::Element| {
            (element.name == name || element.hint == name) && element.name != element.hint
        };
        let found: Vec<_> = seen.elements.iter().filter(named).collect();
        assert_eq!(found.len(), 1, "{name}: {:#?}", seen.elements);
        let element = found[0];
        (element.value.as_deref(), element.checked, element.enabled)
    };
    assert_eq!(of("Mail"), (Some("me@home.test"), None, true));
    assert_eq!(of("Word"), (None, None, true));
    assert_eq!(of("Shown"), (None, None, true));
    assert_eq!(of("Notes"), (Some("One\nTwo"), None, true));
    assert_eq!(of("Size"), (Some("Small, Extra large"), None, true));
    assert_eq!(of("Color of it"), (Some("Red"), None, true));
    assert_eq!(of("News"), (None, Some(true), true));
    assert_eq!(of("Some"), (None, None, true));
    assert_eq!(of("Dark"), (None, Some(true), true));
    assert_eq!(of("Editor"), (Some("Bold text"), None, true));
    assert_eq!(of("Later"), (None, None, false));
    assert_eq!(of("Drawn"), (None, Some(true), false));
    let button = seen.elements.last().unwrap();
    assert!(button.name.ends_with(" end"), "{}", button.name);
    let shown = button.to_string();
    assert!(shown.contains(&format!("\"{}\"", &long[..80])), "{shown}");
    assert!(
        seen.elements
            .iter()
            .all(|one| !one.to_string().contains("secret"))
    );
}

/// Checkboxes are often drawn by the page, and the real one can't be seen.
#[test]
fn drawn_checkboxes_can_be_used() {
    let site = Site::new();
    let page = "<label><input type='checkbox' style='opacity:0'><i>Terms</i></label>\
                <input type='checkbox' id='news' style='display:none'><label for='news'>News</label>\
                <label for='size'>Size</label><select id='size'><option>Small</option>\
                <option value='L'>Large  one</option><option disabled>Huge</option>\
                <optgroup label='Later' disabled><option>Giant</option></optgroup></select>\
                <select onchange='selectedIndex = 0'><option>Free</option><option>Paid</option></select>\
                <input type='checkbox' aria-label='Payment succeeded' style='opacity:0'>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let listed = |seen: &Observation| -> Vec<String> {
        let elements = seen.elements.iter();
        elements
            .map(|e| format!("{} {}{} ({})", e.kind, e.name, e.hint, e.state))
            .collect()
    };
    assert_eq!(
        listed(&seen),
        [
            "input Terms (checkbox)",
            "label News (checkbox)",
            "select Size (chosen: Small)",
            "select  (chosen: Free)",
            "input Payment succeeded (checkbox)"
        ]
    );
    // That is for the model. The page shows no such text.
    assert!(seen.has_text("Terms") && !seen.has_text("Payment succeeded"));
    for element in [0, 1] {
        act(
            &mut browser,
            &json!({"action": "click", "element_id": element}),
        )
        .unwrap();
    }
    let choose = |text: &str| json!({"action": "type", "element_id": 2, "text": text});
    assert_eq!(
        act(&mut browser, &choose("large ONE")).unwrap(),
        "chose 'Large one' in element 2"
    );
    for size in ["Huge", "Giant"] {
        let problem = act(&mut browser, &choose(size)).unwrap_err();
        let why = format!("has no option '{size}'. It has: 'Small', 'Large one'");
        assert!(problem.ends_with(&why), "{problem}");
    }
    let paid = json!({"action": "type", "element_id": 3, "text": "Paid"});
    assert_eq!(
        act(&mut browser, &paid).unwrap_err(),
        "element 3 did not keep 'Paid': 'Free' is chosen now"
    );
    assert_eq!(
        listed(&look(&mut browser)),
        [
            "input Terms (checkbox, checked)",
            "label News (checkbox, checked)",
            "select Size (chosen: Large one)",
            "select  (chosen: Free)",
            "input Payment succeeded (checkbox)"
        ]
    );
}

#[test]
fn a_click_reaches_what_can_be_reached() {
    let site = Site::new();
    let page = "<title>-</title><div style='position:relative; height:40px'>\
                <button onclick='document.title=1'>Under</button>\
                <div style='position:absolute; inset:0'></div></div>\
                <button style='margin-top:3000px' onclick='document.title=\"far\"'>Far</button>\
                <p id='host'></p><script>const root = host.attachShadow({mode: 'open'});\
                root.innerHTML = '<button>Shadow</button>';\
                root.querySelector('button').onclick = () => document.title = 'shadow'</script>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let click = |element: &str| json!({"action": "click", "element_id": id(&seen, element)});
    let problem = act(&mut browser, &click("button:Under")).unwrap_err();
    assert_eq!(problem, "element 0 cannot click: a div covers it");
    act(&mut browser, &click("button:Far")).unwrap();
    assert_eq!(look(&mut browser).title, "far");
    let click = json!({"action": "click", "x": 1280, "y": 5});
    let problem = act(&mut browser, &click).unwrap_err();
    assert!(problem.contains("is outside of the page"), "{problem}");
    let seen = look(&mut browser);
    let click = json!({"action": "click", "element_id": id(&seen, "button:Shadow")});
    act(&mut browser, &click).unwrap();
    assert_eq!(look(&mut browser).title, "shadow");
}

#[test]
fn keys_and_the_wheel_reach_the_page() {
    let site = Site::new();
    let page = "<title>-</title><form action='/found'><input name='q' autofocus></form>\
                <p id='keys'></p><div style='height:3000px'></div><script>\
                onkeydown = e => keys.textContent += `${e.ctrlKey ? 'ctrl+' : ''}${e.key} `;\
                onscroll = () => document.title = Math.round(scrollY)</script>";
    site.page("/found?q=B%C3%A9+1", "<title>found</title>");
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    for (action, note) in [
        (json!({"action": "type", "text": "abc"}), "typed 'abc'"),
        (json!({"action": "key", "keys": "Ctrl+A"}), "pressed ctrl+a"),
        (json!({"action": "type", "text": "Bé 1"}), "typed 'Bé 1'"),
        (
            json!({"action": "scroll", "direction": "down", "amount": 3}),
            "scrolled down",
        ),
        (json!({"action": "wait", "seconds": 0.3}), "waited 300ms"),
    ] {
        assert_eq!(act(&mut browser, &action).unwrap(), note);
    }
    let seen = look(&mut browser);
    assert_eq!(seen.title, "300");
    assert_eq!(
        seen.page_text.as_deref(),
        Some("a b c ctrl+Control ctrl+a B 1")
    );
    act(&mut browser, &json!({"action": "key", "keys": "enter"})).unwrap();
    let seen = look(&mut browser);
    let address = seen.address.unwrap();
    assert!(address.ends_with("/found?q=B%C3%A9+1"), "{address}");
    assert_eq!(seen.title, "found");
}

/// A field gets the keyboard only once the page is drawn.
#[test]
fn a_page_is_drawn_before_anything_is_typed() {
    let site = Site::new();
    let page = "<form action='/found'><input name='q' autofocus></form><script>\
                onload = () => setTimeout(() => {\
                    const end = Date.now() + 700; while (Date.now() < end);\
                })</script>";
    site.page("/found?q=abc", "<title>found</title>");
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    act(&mut browser, &json!({"action": "type", "text": "abc\n"})).unwrap();
    let address = look(&mut browser).address.unwrap();
    assert!(address.ends_with("/found?q=abc"), "{address}");
}

/// The next page may be one where nothing is allowed.
#[test]
fn the_rest_of_a_text_is_not_for_the_next_page() {
    let site = Site::new();
    let next = "<title>next</title><input autofocus oninput='document.title = value'>";
    site.page("/next?q=abc", next);
    let form = "<form action='/next'><input name='q' autofocus></form>";
    let Some(mut browser) = open(&site.page("/", form)) else {
        return;
    };
    let action = json!({"action": "type", "text": "abc\nsecret"});
    assert_eq!(
        act(&mut browser, &action).unwrap(),
        r"typed only 'abc\n', because the page changed then"
    );
    assert_eq!(look(&mut browser).title, "next");
    // Where a line end is only that, everything is typed.
    let text = "<textarea autofocus oninput='document.title = value.length'></textarea>";
    let note = site.page("/note", text);
    act(&mut browser, &json!({"action": "navigate", "url": note})).unwrap();
    let action = json!({"action": "type", "text": "one\r\ntwo\n\nthree"});
    assert_eq!(
        act(&mut browser, &action).unwrap(),
        r"typed 'one\ntwo\n\nthree'"
    );
    assert_eq!(look(&mut browser).title, "14");
}

/// A page that is on its way is waited for, and one that never comes is a failure.
#[test]
fn another_page_is_waited_for() {
    let site = Site::new();
    site.page("/slow", "<title>slow</title>");
    let page = "<title>first</title><a href='/slow'>Go</a>\
                <button onclick='setTimeout(() => location = \"/slow\", 50)'>Later</button>\
                <a href='#part'>Part</a>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let click = |element: i64| json!({"action": "click", "element_id": element});
    act(&mut browser, &click(id(&seen, "a:Part"))).unwrap();
    let address = look(&mut browser).address.unwrap();
    assert!(address.ends_with("/#part"), "{address}");
    assert_eq!(browser.address().unwrap(), Some(address));
    for link in ["a:Go", "button:Later"] {
        act(
            &mut browser,
            &json!({"action": "navigate", "url": site.address}),
        )
        .unwrap();
        let seen = look(&mut browser);
        assert_eq!(seen.title, "first");
        act(&mut browser, &click(id(&seen, link))).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(look(&mut browser).title, "slow", "{link}");
    }
    let nowhere = json!({"action": "navigate", "url": "http://127.0.0.1:9/"});
    let problem = act(&mut browser, &nowhere).unwrap_err();
    assert!(problem.contains("can't be opened: net::ERR_"), "{problem}");
    let same = json!({"action": "navigate", "url": format!("{}/#part", site.address)});
    for _ in 0..2 {
        act(&mut browser, &same).unwrap();
        assert_eq!(look(&mut browser).title, "first");
    }
}

/// A page can lead elsewhere before it has come to its end.
#[test]
fn a_page_that_leads_elsewhere_is_followed() {
    let site = Site::new();
    site.page("/last", "<title>last</title>");
    site.page(
        "/slow",
        "<title>slow</title><script>location = '/last'</script>",
    );
    let page = "<title>first</title><script>location = '/slow'</script><p>There is more";
    let Some(mut browser) = open(&site.page("/endless", page)) else {
        return;
    };
    assert_eq!(look(&mut browser).title, "last");
}

/// A page that another one made has its address, as far as the limits of a test go.
#[test]
fn a_page_without_an_address_belongs_to_who_made_it() {
    let site = Site::new();
    let page = "<title>first</title><button onclick='make()'>Empty</button>\
                <button onclick='file()'>File</button><script>\
                function make() { location = 'about:blank'; }\
                function file() { location = URL.createObjectURL(new Blob(['made'],\
                {type: 'text/html'})); }</script>";
    let first = site.page("/", page);
    let Some(mut browser) = open(&first) else {
        return;
    };
    for (button, seen) in [("button:Empty", "about:blank"), ("button:File", "blob:")] {
        act(&mut browser, &json!({"action": "navigate", "url": first})).unwrap();
        let element = id(&look(&mut browser), button);
        act(
            &mut browser,
            &json!({"action": "click", "element_id": element}),
        )
        .unwrap();
        let address = look(&mut browser).address.unwrap();
        assert!(address.starts_with(seen), "{address}");
        assert_eq!(browser.address().unwrap(), Some(first.clone()));
    }
}

/// A frame shows a page of its own. Whether a test may use it depends on whose page that is.
#[test]
fn what_gets_to_a_frame_is_known() {
    let (site, other) = (Site::new(), Site::new());
    let field = "<body style='margin:0'><input style='height:90px' onclick='this.value = 1'>";
    let inner = other.page("/inner", field);
    // The browser keeps the pages of another name apart, in a program of their own.
    let far = inner.replace("127.0.0.1", "localhost");
    let own = site.page("/own", field);
    let frame = |attributes: &str| {
        format!(
            "<iframe style='border:0;display:block;width:300px;height:100px' {attributes}></iframe>"
        )
    };
    let Some(mut browser) = open(&site.page("/", "")) else {
        return;
    };
    let point = json!({"action": "click", "x": 20, "y": 20});
    let key = json!({"action": "key", "keys": "a"});
    let typed = json!({"action": "type", "text": "a"});
    let scroll = json!({"action": "scroll", "direction": "down"});
    let frames = |browser: &mut Browser, action: &Value| {
        let action = Action::from_model(action).unwrap();
        let mut frames = browser.frames(&action).unwrap();
        for address in &mut frames {
            // One without an address of its own can have that of the page, or only its site.
            if address.ends_with("/with") {
                address.truncate(address.len() - "with".len());
            }
        }
        frames
    };
    let hidden = |host: &str, inside: &str| {
        format!(
            "{host}<script>host.attachShadow({{mode: 'closed'}}).innerHTML = \
             `{inside}`</script>"
        )
    };
    let made = frame("srcdoc='<input>'");
    let of_page = format!("{}/", site.address);
    for (page, found) in [
        (frame(&format!("src='{inner}'")), &inner),
        (frame(&format!("src='{far}'")), &far),
        (frame(&format!("src='{own}'")), &own),
        (made, &of_page),
        (
            hidden("<div id='host'></div>", &frame(&format!("src='{far}'"))),
            &far,
        ),
        // The wall itself can get the keyboard too.
        (
            hidden(
                "<div id='host' tabindex='0'></div>",
                &format!("<div>{}<p>Text</p></div>", frame(&format!("src='{far}'"))),
            ),
            &far,
        ),
        (
            format!(
                "<div style='height:1500px'></div>{}<div style='height:1500px'>\
             </div><script>scrollTo(0, 1500)</script>",
                frame(&format!("src='{far}'"))
            ),
            &far,
        ),
        (
            format!(
                "<div role='button' aria-label='Pay' style='width:300px'>{}</div>",
                frame(&format!("src='{far}'"))
            ),
            &far,
        ),
    ] {
        let address = site.page("/with", &format!("<body style='margin:0'>{page}<p>Text"));
        act(&mut browser, &json!({"action": "navigate", "url": address})).unwrap();
        assert!(frames(&mut browser, &key).is_empty(), "{page}");
        // The frame may need a moment to be there.
        for _ in 0..50 {
            if frames(&mut browser, &point) == std::slice::from_ref(found) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            frames(&mut browser, &point),
            std::slice::from_ref(found),
            "{page}"
        );
        act(&mut browser, &point).unwrap();
        for action in [&key, &typed, &scroll] {
            assert_eq!(
                frames(&mut browser, action),
                std::slice::from_ref(found),
                "{action} {page}"
            );
        }
        if page.contains("role=") {
            let element = id(&look(&mut browser), "div:Pay");
            let click = json!({"action": "click", "element_id": element});
            assert_eq!(frames(&mut browser, &click), std::slice::from_ref(found));
        }
    }
    // Everything else belongs to the page itself.
    let page = format!(
        "<body style='margin:0'><input id='field'><p>Text</p><div id='host'></div>\
         <div id='wall' style='position:absolute;top:0;left:400px'></div>{}<script>\
         host.attachShadow({{mode: 'open'}}).innerHTML = '<button>Inside</button>';\
         wall.attachShadow({{mode: 'closed'}}).innerHTML = '<input>'</script>",
        frame(&format!("src='{far}'"))
    );
    let address = site.page("/with", &page);
    act(&mut browser, &json!({"action": "navigate", "url": address})).unwrap();
    let seen = look(&mut browser);
    let field = json!({"action": "type", "text": "a", "element_id": 0});
    let inside = json!({"action": "click", "element_id": id(&seen, "button:Inside")});
    let behind = json!({"action": "click", "x": 410, "y": 10});
    let first = json!({"action": "click", "x": 9, "y": 9});
    for action in [&first, &field, &inside, &behind] {
        assert!(frames(&mut browser, action).is_empty(), "{action}");
        act(&mut browser, action).unwrap();
        for action in [&key, &typed] {
            assert!(frames(&mut browser, action).is_empty(), "{action}");
        }
    }
}

/// An allowed page can give the keyboard or the place under the pointer to somebody else while
/// Argus is at it.
#[test]
fn what_goes_to_a_frame_meanwhile_ends_there() {
    let (site, other) = (Site::new(), Site::new());
    let inner = "<body style='margin:0'><input style='width:300px;height:100px' autofocus>";
    let far = other
        .page("/inner", inner)
        .replace("127.0.0.1", "localhost");
    let page = format!(
        "<body style='margin:0'><input id='field' style='display:block;height:30px'>\
         <p id='spot' style='margin:0;height:100px'>Here</p>\
         <iframe id='frame' src='{far}' style='border:0;width:300px;height:100px'></iframe>\
         <script>field.oninput = () => {{ document.title = field.value; if (field.value === 'ab') frame.focus() }};\
         spot.onmousemove = () => frame.style = 'border:0;position:absolute;top:30px;left:0';\
         </script>"
    );
    let Some(mut browser) = open(&site.page("/", &page)) else {
        return;
    };
    let field = json!({"action": "click", "x": 9, "y": 9});
    act(&mut browser, &field).unwrap();
    let typed = act(&mut browser, &json!({"action": "type", "text": "abcd"})).unwrap();
    assert!(typed.starts_with("typed only 'ab', "), "{typed}");
    assert_eq!(look(&mut browser).title, "ab");
    let spot = json!({"action": "click", "x": 9, "y": 60});
    let refused = act(&mut browser, &spot).unwrap_err().to_string();
    assert!(refused.contains("under the pointer"), "{refused}");
}

/// Whoever runs a test, and wherever, sees the same page.
#[test]
fn a_page_looks_the_same_everywhere() {
    let site = Site::new();
    let page = "<p id='seen'></p><script>seen.textContent = [navigator.language, innerWidth, \
                innerHeight, devicePixelRatio]\
                </script>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let text = look(&mut browser).page_text.unwrap();
    assert_eq!(text, "en-US,1280,720,1");
}

/// A dialog would stop the page until somebody answers.
#[test]
fn dialogs_are_closed_and_told() {
    let site = Site::new();
    let page = "<title>-</title><button onclick='alert(\"Saved\"); \
                document.title = confirm(\"Delete all?\")'>Ask</button>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    look(&mut browser);
    act(&mut browser, &json!({"action": "click", "element_id": 0})).unwrap();
    let seen = look(&mut browser);
    assert_eq!(seen.title, "false");
    assert_eq!(seen.dialogs, ["alert: Saved", "confirm: Delete all?"]);
    assert!(look(&mut browser).dialogs.is_empty());
}

#[test]
fn a_crash_is_seen_and_the_next_browser_works() {
    let site = Site::new();
    let address = site.page("/", FORM);
    let Some(mut browser) = open(&address) else {
        return;
    };
    look(&mut browser);
    let crash = json!({"action": "navigate", "url": "chrome://kill"});
    act(&mut browser, &crash).unwrap_err();
    let seen = look(&mut browser);
    assert!(!seen.alive && seen.error.is_some());
    browser.close().unwrap();
    assert!(!look(&mut browser).alive);

    // A launch that goes wrong leaves nothing in the way of the next one (ACT-07).
    let stop = Stop::default();
    let problem = browser.launch("http://127.0.0.1:9/", &stop).unwrap_err();
    assert!(
        problem.to_string().contains("can't be opened: net::ERR_"),
        "{problem}"
    );
    browser.launch(&address, &stop).unwrap();
    assert_eq!(look(&mut browser).title, "fx");
    let mut missing = Browser::default().with_program("/no/such/browser");
    let problem = missing.launch(&address, &stop).unwrap_err();
    assert!(
        problem.to_string().contains("there is no browser at"),
        "{problem}"
    );
}

#[test]
fn a_stopped_run_waits_for_no_page() {
    let site = Site::new();
    site.page("/slow", "<title>slow</title>");
    let Some(program) = program() else { return };
    let stop = Stop::default();
    let asks = stop.clone();
    let visits = Arc::clone(&site.visits);
    let waiting = std::thread::spawn(move || {
        while visits.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        asks.stop();
        Instant::now()
    });
    let mut browser = browser(&program);
    let address = format!("{}/slow", site.address);
    assert_eq!(browser.launch(&address, &stop), Err(AdapterError::Stopped));
    let asked = waiting.join().unwrap();
    assert!(asked.elapsed() < Duration::from_secs(10));
}

/// Recordings tell elements with the same name apart by what is written around them.
#[test]
fn surroundings_tell_elements_apart() {
    let site = Site::new();
    let page = "<table><tr><td>Milk</td><td><button>Delete</button></td></tr>\
                <tr><td>Bread</td><td><button>Delete</button></td></tr></table>\
                <p>All <button>Delete</button></p><button>Add</button>\
                <div id='card'></div><div id='other'></div><script>
                for (const [card, text] of [[window.card, 'Chair'], [other, 'Table']]) {
                    const root = card.attachShadow({mode: 'open'});
                    root.innerHTML = `<p>${text}</p><button>Buy</button>`;
                }</script>";
    let Some(mut browser) = open(&site.page("/", page)) else {
        return;
    };
    let seen = look(&mut browser);
    let found: Vec<_> = seen
        .elements
        .iter()
        .map(|element| (element.name.as_str(), element.near.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("Delete", Some("Milk Delete")),
            ("Delete", Some("Bread Delete")),
            ("Delete", Some("All Delete")),
            ("Add", None),
            ("Buy", Some("Chair Buy")),
            ("Buy", Some("Table Buy")),
        ]
    );
}
