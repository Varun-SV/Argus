"""The text a web page shows, for checks that Argus evaluates itself.

``innerText`` comes close, but it stops at shadow roots, and it includes text that is
transparent or cut off completely, such as a message in a panel that is still closed.
This reads the page in the order of its layout instead, and sets text apart the way it
stands on the page: side by side with a space, above each other with a new line.

What a person can scroll to counts as shown. So does text that another element covers,
that a ``clip-path`` or a mask takes away, or that has the color of its background.
Not read, on purpose: text inside frames, text that only the stylesheet adds (the page
does not tell where it stands, so it could be out of sight), text in pictures, and what
is typed into a field.
"""

MAX_PAGE_TEXT = 1_000_000

PAGE_TEXT_JS = r"""limit => {
    let text = '';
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

    // The window scrolls as the root element says, or the body when the root says nothing.
    const root = getComputedStyle(document.documentElement);
    const bodyScrollsWindow = root.overflowX === 'visible' && root.overflowY === 'visible';

    // What is placed absolutely or fixed is cut off by the box that it is placed in, not by the
    // ones between. ``placed`` has the area for each: that of the last box that holds such content.
    const moves = ['transform', 'translate', 'rotate', 'scale', 'perspective', 'filter', 'backdropFilter'];
    const holdsFixed = style => moves.some(way => style[way] && style[way] !== 'none')
        || /paint|layout|strict|content/.test(style.contain) || /transform|perspective|filter/.test(style.willChange);
    const read = (node, area, placed) => {
        if (text.length >= limit) return;
        const style = getComputedStyle(node);
        if (style.display !== 'contents' && !node.checkVisibility({opacityProperty: true})) return;
        if (style.contentVisibility === 'hidden') return;
        if (style.position === 'fixed' || style.position === 'absolute') area = placed[style.position];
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
        for (const child of children) {
            if (child.nodeType === Node.TEXT_NODE && !closed) readText(child, style, area);
            if (child.nodeType === Node.ELEMENT_NODE && (!closed || child.localName === 'summary')) {
                read(child, area, placed);
            }
        }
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
    return text.slice(0, limit);
}"""
