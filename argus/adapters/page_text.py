"""The text a web page shows, for checks that Argus evaluates itself.

``innerText`` comes close, but it stops at shadow roots, and it includes text that is
transparent or cut off completely, such as a message in a panel that is still closed.
This reads the page in the order of its layout instead, and sets text apart the way it
stands on the page: side by side with a space, above each other with a new line.

What needs scrolling counts as shown. What another element covers counts too, and text
inside frames is not read.
"""

MAX_PAGE_TEXT = 1_000_000

PAGE_TEXT_JS = r"""limit => {
    let text = '';
    let last = null;    // where the text so far ends
    let apart = false;  // whether a box ended or began since then

    const everywhere = {left: -Infinity, top: -Infinity, right: Infinity, bottom: Infinity};
    const cut = (a, b) => ({
        left: Math.max(a.left, b.left), top: Math.max(a.top, b.top),
        right: Math.min(a.right, b.right), bottom: Math.min(a.bottom, b.bottom),
    });
    const hasSize = r => r.right - r.left > 1 && r.bottom - r.top > 1;

    // The area in which an element's content can be seen, given the area for the element.
    const inside = (node, style, area) => {
        if (/^(inline|contents)$/.test(style.display)) return area;
        const axes = [style.overflowX, style.overflowY];
        if (axes.every(way => way === 'visible')) return area;
        const box = cut(node.getBoundingClientRect(), area);
        const [x, y] = axes.map(way =>
            way === 'visible' ? area : /^(auto|scroll)$/.test(way) && hasSize(box) ? everywhere : box);
        return {left: x.left, right: x.right, top: y.top, bottom: y.bottom};
    };

    const separator = next => {
        if (!last || !apart) return '';
        const shared = Math.min(last.bottom, next.bottom) - Math.max(last.top, next.top);
        if (shared < Math.min(last.bottom - last.top, next.bottom - next.top) / 2) return '\n';
        const touching = [next.left - last.right, last.left - next.right].some(gap => Math.abs(gap) <= 1);
        return touching ? '' : ' ';
    };

    const readText = (node, style, area) => {
        if (style.visibility !== 'visible') return;
        const range = document.createRange();
        range.selectNodeContents(node);
        const shown = [...range.getClientRects()].filter(rect => hasSize(cut(rect, area)));
        if (!shown.length) return;
        text += separator(shown[0]);
        text += style.whiteSpace.startsWith('pre') ? node.data : node.data.replace(/\s+/g, ' ');
        last = shown[shown.length - 1];
        apart = false;
    };

    // ``positioned`` is the area for what is placed absolutely, which a box only cuts off
    // when it is positioned itself.
    const read = (node, area, positioned) => {
        if (text.length >= limit) return;
        const style = getComputedStyle(node);
        if (style.display !== 'contents' && !node.checkVisibility({opacityProperty: true})) return;
        if (style.contentVisibility === 'hidden') return;
        if (style.position === 'fixed') {
            area = positioned = {left: 0, top: 0, right: innerWidth, bottom: innerHeight};
        } else if (style.position === 'absolute') {
            area = positioned;
        }
        if (node !== document.body) area = inside(node, style, area);
        if (style.position !== 'static' || style.transform !== 'none') positioned = area;

        const ownBox = node.localName === 'br' || !/^(inline|contents)$/.test(style.display);
        const closed = node.localName === 'details' && !node.open;
        const slotted = node.localName === 'slot' ? node.assignedNodes() : [];
        apart = apart || ownBox;
        for (const child of slotted.length ? slotted : (node.shadowRoot || node).childNodes) {
            if (child.nodeType === Node.TEXT_NODE && !closed) readText(child, style, area);
            if (child.nodeType === Node.ELEMENT_NODE && (!closed || child.localName === 'summary')) {
                read(child, area, positioned);
            }
        }
        apart = apart || ownBox;
    };

    if (document.body) {
        // Nothing can be scrolled to above the page, or left of it unless it is written that way.
        const leftwards = getComputedStyle(document.documentElement).direction === 'rtl';
        const page = {...everywhere, top: -scrollY, left: leftwards ? -Infinity : -scrollX};
        read(document.body, page, page);
    }
    return text.slice(0, limit);
}"""
