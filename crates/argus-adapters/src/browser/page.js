// What Argus runs in a page. The page itself can't see it, because it is in a world of its own.
//
// ``look`` reads what a page shows. Its rules are those of ``argus/adapters/page_text.py``:
// in the order of the layout, with open shadow roots and slots, side by side with a space and
// above each other with a new line. What a person can scroll to counts as shown. So does text
// that another element covers, that a ``clip-path`` or a mask takes away, or that has the
// color of its background. Not read, on purpose: text inside frames, text that only the
// stylesheet adds, text in pictures, and what is typed into a field.
//
// Beyond that it lists the elements that can be used. Only what the page shows is in the list.
({
    // A page is drawn for the first time a moment after it has loaded. Only then does a field
    // with ``autofocus`` get the keyboard. A page that is never drawn isn't waited for.
    drawn() {
        return new Promise((done) => {
            requestAnimationFrame(() => setTimeout(done));
            setTimeout(done, 2000);
        });
    },

    look(limit, most) {
        let text = '';
        const nodes = [];     // what can be used or finds the way
        const elements = [];  // what describes each of them
        let more = false;   // whether there is more than is read
        let unread = 0;     // how many elements were left out because of that
        let last = null;    // where the text so far ends
        let apart = false;  // whether a box ended or began since then

        const cut = (a, b) => ({
            left: Math.max(a.left, b.left), top: Math.max(a.top, b.top),
            right: Math.min(a.right, b.right), bottom: Math.min(a.bottom, b.bottom),
        });
        const hasSize = (r, height = 0) => r.right - r.left > 1 && r.bottom - r.top > Math.max(1, height);
        // A line counts once a third of its height can be seen.
        const isShown = (r, area) => hasSize(cut(r, area), (r.bottom - r.top) / 3);
        const isWhole = (r, area) => r.left > area.left - 1 && r.right < area.right + 1
            && r.top > area.top - 1 && r.bottom < area.bottom + 1;

        // The area in which an element's content can be seen, given the area for the element:
        // its box, and as far beyond it as its content can be scrolled.
        const inside = (node, style, area) => {
            if (/^(inline|contents)$/.test(style.display)) return area;
            const contained = /paint|strict|content/.test(style.contain) || style.contentVisibility === 'auto';
            const [cutsX, cutsY] = [style.overflowX, style.overflowY].map(way => contained || way !== 'visible');
            if (!cutsX && !cutsY) return area;
            const own = node.getBoundingClientRect();
            // Borders and scroll distances don't know about a transform that resizes the box.
            const [scaleX, scaleY] = [own.width / node.offsetWidth || 1, own.height / node.offsetHeight || 1];
            const border = side => parseFloat(style[`border${side}Width`]) || 0;
            const box = cut(area, {
                left: own.left + border('Left') * scaleX, right: own.right - border('Right') * scaleX,
                top: own.top + border('Top') * scaleY, bottom: own.bottom - border('Bottom') * scaleY,
            });
            const scrolls = way => hasSize(box) && /^(auto|scroll)$/.test(way);
            const moreX = scrolls(style.overflowX) ? (node.scrollWidth - node.clientWidth) * scaleX : 0;
            const moreY = scrolls(style.overflowY) ? (node.scrollHeight - node.clientHeight) * scaleY : 0;
            // A box that is filled from the other end starts there, and its scroll position goes below zero.
            const flips = way => /flex$/.test(style.display) && (style.flexDirection === `${way}-reverse`
                || (!style.flexDirection.startsWith(way) && style.flexWrap === 'wrap-reverse'));
            const fromRight = style.writingMode === 'vertical-rl' || (style.direction === 'rtl') !== flips('row');
            const before = moreX && (fromRight ? moreX : 0) + node.scrollLeft * scaleX;
            const above = moreY && (flips('column') ? moreY : 0) + node.scrollTop * scaleY;
            return {
                left: cutsX ? box.left - before : area.left, right: cutsX ? box.right + moreX - before : area.right,
                top: cutsY ? box.top - above : area.top, bottom: cutsY ? box.bottom + moreY - above : area.bottom,
            };
        };

        const separator = next => {
            if (!last) return '';
            const shared = Math.min(last.bottom, next.bottom) - Math.max(last.top, next.top);
            const sideBySide = shared >= Math.min(last.bottom - last.top, next.bottom - next.top) / 2;
            if (!sideBySide) return apart ? '\n' : '';
            const gap = Math.max(next.left - last.right, last.left - next.right);
            return gap > 1 || (apart && gap < -1) ? ' ' : '';
        };

        const range = document.createRange();
        const letters = new Intl.Segmenter();
        const rects = (node, start, end) => {
            range.setStart(node, start);
            range.setEnd(node, end);
            return [...range.getClientRects()];
        };

        // What is left of a text when the edge of its area runs through it.
        const shownPart = (node, area) => {
            let part = '';
            for (const {0: word, index} of node.data.matchAll(/\s+|\S+/g)) {
                const places = rects(node, index, index + word.length);
                if (/\s/.test(word) || places.every(r => isWhole(r, area))) part += word;
                else if (places.some(r => isShown(r, area))) {
                    for (const {segment, index: at} of letters.segment(word)) {
                        const place = rects(node, index + at, index + at + segment.length);
                        if (place.some(r => isShown(r, area))) part += segment;
                    }
                }
            }
            return part;
        };

        const readText = (node, style, area) => {
            if (style.visibility !== 'visible') return;
            const all = rects(node, 0, node.data.length);
            const shown = all.filter(r => isShown(r, area));
            if (!shown.length) return;
            const part = all.every(r => isWhole(r, area)) ? node.data : shownPart(node, area);
            text += separator(shown[0]);
            text += /^(pre|break)/.test(style.whiteSpace) ? part : part.replace(/\s+/g, ' ');
            last = shown[shown.length - 1];
            apart = false;
        };

        const USABLE = 'a, button, input, select, textarea, summary, h1, h2, h3, [aria-label], [role], '
            + '[contenteditable=""], [contenteditable="true"]';
        const FIELDS = 'input, select, textarea';
        const words = text => (text || '').replace(/\s+/g, ' ').trim();
        // What the list can still hold. An element that others are inside of says again what
        // they say, so a page could otherwise fill the memory. A part of a text would look like all
        // of it, so what has no room is left out.
        let room = 5 * limit;
        const fit = text => {
            if (text.length > room) {
                more = true;
                return null;
            }
            room -= text.length;
            return text;
        };

        // What describes an element that shows nothing itself. It is for a model, and no proof
        // that the page shows it.
        const describe = node => {
            const isShown = label => label.checkVisibility({opacityProperty: true, visibilityProperty: true});
            // A label around a list would otherwise say every choice too.
            const choices = node.localName === 'select' ? node.innerText : '';
            const saidBy = label => label.innerText.replace(choices, () => ' ');
            const images = () => [...node.querySelectorAll('img[alt]')].map(image => image.alt);
            for (const way of [
                () => [...(node.labels || [])].filter(isShown).map(saidBy),
                () => [node.matches('[type=submit], [type=reset], [type=button]') ? node.value : ''],
                () => [node.placeholder], () => [node.alt], images, () => [node.title],
            ]) {
                const found = words(way().join(' '));
                if (found) return found;
            }
            return '';
        };
        const stateOf = node => {
            const state = [];
            if (node.localName === 'input' && node.type !== 'text') state.push(node.type);
            if (node.checked) state.push('checked');
            if (node.localName === 'select') state.push(`chosen: ${words([...node.selectedOptions].map(o => o.text).join(', ')).slice(0, 80)}`);
            else if (/^(text|password|email|number|search|tel|url|textarea)$/.test(node.type) && node.value) state.push('filled');
            return state.join(', ');
        };

        const isChecked = node => {
            if (node.matches('input[type=checkbox], input[type=radio]')) {
                return node.indeterminate ? null : node.checked;
            }
            return {true: true, false: false}[node.getAttribute('aria-checked')] ?? null;
        };
        // What a field holds, unless that is a secret or no text.
        const heldBy = node => {
            const other = /^(password|file|hidden|checkbox|radio|submit|reset|button|image)$/;
            if (node.localName === 'select') return [...node.selectedOptions].map(o => words(o.text)).join(', ');
            if (node.matches('input, textarea')) {
                const isSecret = other.test(node.type) || /password|one-time-code/.test(node.autocomplete);
                return isSecret ? null : node.value;
            }
            if (!node.matches('[contenteditable=""], [contenteditable="true"]')) return null;
            // An editor shows its text with spaces of its own, and without the last line break.
            return node.innerText.replace(/\u00a0/g, ' ').replace(/\n+$/, '');
        };

        // Keep an element that is shown. ``start`` is where its text begins, and ``place`` is
        // where it stands in the list: before those inside of it. What can't be ``seen`` has no
        // name, because a name is as good as a text that the page shows. Nor does one have a name
        // that wasn't read to its end.
        const note = (node, style, area, start, place, {seen = true, whole = true} = {}) => {
            if (style.visibility !== 'visible') return;
            if (!node.matches(USABLE) && !(node.localName === 'label' && node.control)) return;
            if (![...node.getClientRects()].some(r => isShown(r, area))) return;
            if (nodes.length >= most) {
                more = true;
                return;
            }
            const box = node.getBoundingClientRect();
            const called = words(node.getAttribute('aria-label'));
            const name = whole ? words(text.slice(start)) || (seen ? called : '') : '';
            // Where a label stands for a field that isn't shown, the field says what is chosen.
            const field = node.localName === 'label' && node.control || node;
            const label = (called !== name && called) || describe(node);
            const value = heldBy(field);
            nodes.splice(place, 0, node);
            elements.splice(place, 0, {
                kind: node.localName, name: fit(name) ?? '',
                label: fit(label) ?? '', state: stateOf(field),
                enabled: !field.matches(':disabled') && !this.above(field, '[aria-disabled=true]'),
                checked: isChecked(field), value: value && fit(value),
                edges: [box.left, box.top, box.right, box.bottom].map(Math.trunc),
            });
        };

        // The window scrolls as the root element says, or the body when the root says nothing.
        const root = getComputedStyle(document.documentElement);
        const bodyScrollsWindow = root.overflowX === 'visible' && root.overflowY === 'visible';

        // What is placed absolutely or fixed is cut off by the box that it is placed in, not by the
        // ones between. ``placed`` has the area for each: that of the last box that holds such content.
        const moves = ['transform', 'translate', 'rotate', 'scale', 'perspective', 'filter', 'backdropFilter'];
        const holdsFixed = style => moves.some(way => style[way] && style[way] !== 'none')
            || /paint|layout|strict|content/.test(style.contain) || /transform|perspective|filter/.test(style.willChange);
        const read = (node, area, placed) => {
            if (text.length >= limit) {
                more = true;
                unread += 1;
                return;
            }
            const style = getComputedStyle(node);
            // Above a nicely drawn checkbox there is often the real one, and it is transparent.
            const seen = style.display === 'contents' || node.checkVisibility({opacityProperty: true});
            if (!seen && !(node.matches(FIELDS) && node.checkVisibility())) return;
            if (style.contentVisibility === 'hidden') return;
            if (style.position === 'fixed' || style.position === 'absolute') area = placed[style.position];
            const around = area;
            if (!seen) return note(node, style, around, text.length, nodes.length, {seen: false});
            if (node !== document.body || !bodyScrollsWindow) area = inside(node, style, area);
            if (holdsFixed(style)) placed = {absolute: area, fixed: area};
            else if (style.position !== 'static') placed = {...placed, absolute: area};

            const ownBox = node.localName === 'br' || !/^(inline|contents)$/.test(style.display);
            const closed = node.localName === 'details' && !node.open;
            const slotted = node.localName === 'slot' ? node.assignedNodes() : [];
            const children = slotted.length ? slotted : [...(node.shadowRoot || node).childNodes];
            if (/(flex|grid)$/.test(style.display)) {
                const order = child => child.nodeType === Node.ELEMENT_NODE ? Number(getComputedStyle(child).order) : 0;
                children.sort((a, b) => order(a) - order(b));
                if (/flex$/.test(style.display) && style.flexDirection.endsWith('reverse')) children.reverse();
            }
            apart = apart || ownBox;
            const [start, place, left] = [text.length, nodes.length, unread];
            for (const child of children) {
                if (child.nodeType === Node.TEXT_NODE && !closed) readText(child, style, area);
                if (child.nodeType === Node.ELEMENT_NODE && (!closed || child.localName === 'summary')) {
                    read(child, area, placed);
                }
            }
            note(node, style, around, start, place, {whole: unread === left});
            apart = apart || ownBox;
        };

        if (document.body) {
            const scroll = bodyScrollsWindow ? getComputedStyle(document.body) : root;
            const [lockedX, lockedY] = [scroll.overflowX, scroll.overflowY].map(way => /^(hidden|clip)$/.test(way));
            // Nothing can be scrolled to above the page, or left of it unless it is written that way.
            const page = {
                left: lockedX ? 0 : root.direction === 'rtl' ? -Infinity : -scrollX,
                right: lockedX ? innerWidth : Infinity,
                top: lockedY ? 0 : -scrollY, bottom: lockedY ? innerHeight : Infinity,
            };
            const view = {left: 0, top: 0, right: innerWidth, bottom: innerHeight};
            read(document.body, page, {absolute: page, fixed: view});
        }
        // A label is only needed where the field that it belongs to can't be seen itself.
        const needed = [...nodes.keys()].filter(i => nodes[i].localName !== 'label' || !nodes.includes(nodes[i].control));
        // What the surroundings of an element say, if others are called the same: those as far as
        // they hold no other of them, such as a line of a table.
        const groups = Map.groupBy(needed, i => JSON.stringify([elements[i].kind, elements[i].name, elements[i].label]));
        const parent = node => node.assignedSlot || node.parentNode || node.host;
        // A component says what is behind its wall.
        const said = node => {
            const behind = [...(node.shadowRoot || node).children].filter(child => child.checkVisibility());
            return node.shadowRoot || node.innerText === undefined ? behind.map(said).join(' ') : node.innerText;
        };
        for (const group of groups.values()) {
            if (group.length < 2) continue;
            const inside = new Map();
            for (const i of group) {
                for (let at = nodes[i]; at; at = parent(at)) inside.set(at, (inside.get(at) || 0) + 1);
            }
            for (const i of group) {
                let around = nodes[i];
                while (inside.get(parent(around)) === 1) around = parent(around);
                const near = words(said(around));
                // A part of it could be around another one too.
                if (near.length <= 2000) elements[i].near = near;
            }
        }
        return {
            nodes: needed.map(i => nodes[i]),
            seen: {
                title: document.title, address: location.href, text: text.slice(0, limit),
                cut: more || text.length > limit,
                elements: needed.map(i => elements[i]),
            },
        };
    },

    // The nearest element around a node that fits, or itself. Walls of components don't count.
    above(node, selector) {
        for (let at = node; at; at = at.assignedSlot || at.parentNode || at.host) {
            if (at.matches?.(selector)) return at;
        }
        return null;
    },

    // Whether an element of ``nodes`` can be used now, and where it can be clicked.
    async ready(nodes, index, typing) {
        const node = nodes[index];
        const size = r => r.width > 0 && r.height > 0;
        if (!node) return {problem: 'unknown'};
        if (!node.isConnected) return {problem: 'stale'};
        if (!node.checkVisibility({visibilityProperty: true}) || ![...node.getClientRects()].some(size)) {
            return {problem: 'hidden'};
        }
        if (node.matches(':disabled') || this.above(node, '[aria-disabled=true]')) return {problem: 'disabled'};
        const tag = node.localName;
        const type = tag === 'input' ? node.type : '';
        if (typing) {
            const typed = ['text', 'password', 'email', 'number', 'search', 'tel', 'url',
                'date', 'time', 'datetime-local', 'month', 'week', 'color', 'range'];
            const field = tag === 'textarea' || (tag === 'input' && typed.includes(type));
            const open = field ? !node.readOnly : tag === 'select' || node.isContentEditable;
            return open ? {tag, type} : {problem: 'not editable', tag, type};
        }

        node.scrollIntoViewIfNeeded();
        // What still moves would be somewhere else by the time of the click.
        const place = () => JSON.stringify(node.getBoundingClientRect());
        for (let last = '', frames = 0; last !== place() && frames < 60; frames++) {
            last = place();
            await new Promise(requestAnimationFrame);
        }
        let other = null;
        for (const r of node.getClientRects()) {
            const [left, right] = [Math.max(r.left, 0), Math.min(r.right, innerWidth)];
            const [top, bottom] = [Math.max(r.top, 0), Math.min(r.bottom, innerHeight)];
            if (left >= right || top >= bottom) continue;
            const [x, y] = [(left + right) / 2, (top + bottom) / 2];
            let hit = document.elementFromPoint(x, y);
            for (let deeper; hit?.shadowRoot && (deeper = hit.shadowRoot.elementFromPoint(x, y)) && deeper !== hit;) {
                hit = deeper;
            }
            const own = at => at === node || at.control === node || (node.control && at === node.control);
            for (let at = hit; at; at = at.assignedSlot || at.parentNode || at.host) {
                if (own(at)) return {tag, type, x, y};
            }
            other ||= hit;
        }
        return other ? {problem: 'covered', by: other.localName} : {problem: 'out of reach'};
    },

    // Get an element ready for a new text. Some take it only as a value, and have it then.
    fill(nodes, index, text) {
        const node = nodes[index];
        const changed = () => {
            for (const name of ['input', 'change']) {
                node.dispatchEvent(new Event(name, {bubbles: true, composed: true}));
            }
        };
        node.focus();
        if (node.localName === 'select') {
            const same = text => text.replace(/\s+/g, ' ').trim().toLowerCase();
            // A whole group of them can be disabled too.
            const options = [...node.options].filter(option => !option.matches(':disabled'));
            const option = options.find(o => same(o.text) === same(text)) || options.find(o => o.value === text);
            if (!option) return {problem: 'no such option', options: options.map(o => o.text).slice(0, 50)};
            node.value = option.value;
            option.selected = true;
            changed();
            return {done: true, chosen: option.text};
        }
        if (node.localName === 'input' && /^(date|time|datetime-local|month|week|color|range)$/.test(node.type)) {
            node.value = text;
            changed();
            return {done: true};
        }
        if (node.select) {
            node.select();
        } else {
            getSelection().selectAllChildren(node);
        }
        let active = document.activeElement;
        while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
        return active === node || active?.contains(node) ? {done: false} : {problem: 'no focus'};
    },

    // Where the page is scrolled to.
    scrolled() {
        return [scrollX, scrollY];
    },

    // What has the keyboard, as far as the page says. It doesn't say what is behind a closed wall.
    active() {
        let active = document.activeElement;
        while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
        return active || document;
    },

    // Where the page is. One without an address of its own belongs to the page that made it.
    address() {
        const isMade = location.protocol === 'about:' || location.protocol === 'blob:';
        return isMade && self.origin !== 'null' ? self.origin + '/' : document.URL;
    },

    // What an element holds now.
    value(nodes, index) {
        const node = nodes[index];
        if (node.localName === 'select') return [...node.selectedOptions].map(option => option.text).join(', ');
        return node.value ?? node.innerText;
    },
})
