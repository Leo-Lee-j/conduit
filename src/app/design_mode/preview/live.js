// (source)("capture") returns an opaque JSON object or null. Hold it for one WebView/reload.
// (source)("show", baseline) checks the full URL, recovers scroll and queues a comparison.
// Its synchronous boolean reports acceptance. Pending work belongs to this document only.
((action, baseline, viewScale = 1) => {
    const MAX_ELEMENTS = 1400, MAX_ROWS = 180, MAX_SCROLLERS = 8, MAX_MARKS = 4;
    const active = Symbol.for('conduit.design.live.cleanup');
    const root = document.documentElement;
    if (!root || !document.body || location.href.length > 2048) return action === 'capture' ? null : false;

    // Send signatures across the bridge. Bound work on long text and data URLs.
    function hash(value, seed = 2166136261) {
        const length = value.length;
        if (length > 384) value = value.slice(0, 192) + value.slice(-192);
        let h = Math.imul(seed ^ length, 16777619);
        for (let i = 0; i < value.length; i++) h = Math.imul(h ^ value.charCodeAt(i), 16777619);
        return h >>> 0;
    }

    const ignored = new Set(['head', 'script', 'style', 'link', 'template', 'noscript']);
    function* walk(parent, parentKey, budget, depth = 0) {
        const counts = new Map();
        for (let el = parent.firstElementChild; el; el = el.nextElementSibling) {
            if (budget.left <= 0) { budget.complete = false; break; }
            budget.left--;
            const tag = el.localName;
            if (ignored.has(tag)) continue;
            const index = counts.get(tag) || 0;
            counts.set(tag, index + 1);
            const group = hash(tag, parentKey);
            const id = el.getAttribute('id');
            const key = id ? hash(id, hash(tag)) : hash(String(index), group);
            yield { el, key, parentKey, family: id ? key : group };
            if (!el.firstElementChild) continue;
            if (depth < 64) yield* walk(el, key, budget, depth + 1);
            else budget.complete = false;
        }
    }

    const attributes = ['alt', 'title', 'aria-label', 'aria-expanded', 'aria-checked', 'placeholder',
        'href', 'src', 'srcset', 'open', 'disabled', 'checked', 'selected', 'd', 'points', 'viewBox'];
    function content(el, style) {
        let h = 0;
        for (const name of attributes) {
            const value = el.getAttribute(name);
            if (value !== null) h = hash(value, hash(name, h));
        }
        // Own text only. Reading innerText/textContent on every ancestor repeats entire subtrees.
        if (el.localName === 'textarea') return h;
        if (el.localName === 'input' && ['button', 'submit', 'reset'].includes(el.type)) {
            h = hash(el.getAttribute('value') || '', h);
        }
        const collapsesSpaces = style.whiteSpace === 'normal' || style.whiteSpace === 'nowrap';
        let count = 0;
        for (let n = el.firstChild; n && count++ < 32; n = n.nextSibling) {
            if (n.nodeType !== Node.TEXT_NODE) continue;
            let text = n.substringData(0, 384);
            if (n.length > 384) {
                text = text.slice(0, 192) + n.substringData(n.length - 192, 192);
                h = hash(String(n.length), h);
            }
            if (collapsesSpaces) {
                text = text.replace(/[\t\n\r\f ]+/g, ' ');
                if (style.display !== 'inline' && !n.previousSibling && !n.nextSibling) text = text.trim();
            }
            if (text.trim()) h = hash(text, h);
        }
        return h;
    }

    const properties = ['color', 'backgroundColor', 'backgroundImage', 'fontFamily', 'fontSize', 'fontStyle',
        'fontWeight', 'lineHeight', 'letterSpacing', 'textAlign', 'textDecoration', 'borderTop', 'borderBottom',
        'borderLeft', 'borderRight', 'borderRadius', 'backgroundPosition', 'backgroundSize', 'transform',
        'boxShadow', 'opacity', 'filter', 'objectFit', 'fill', 'stroke'];
    function paint(style) {
        let h = 0;
        for (const property of properties) h = hash(style[property], h);
        return h;
    }

    // Frame coordinates used to draw the marks. Compare the original, unclipped box so
    // that resizing a partially visible element also counts as a change.
    function clippedBox(el, rect, viewport, clips) {
        function clipFor(parent) {
            if (!parent || parent === document.body || parent === root) return viewport;
            if (clips.has(parent)) return clips.get(parent);
            const inherited = clipFor(parent.parentElement);
            const style = getComputedStyle(parent);
            const box = [...inherited];
            if (style.overflowX !== 'visible' || style.overflowY !== 'visible') {
                const r = parent.getBoundingClientRect();
                if (style.overflowX !== 'visible') { box[0] = Math.max(box[0], r.left); box[2] = Math.min(box[2], r.right); }
                if (style.overflowY !== 'visible') { box[1] = Math.max(box[1], r.top); box[3] = Math.min(box[3], r.bottom); }
            }
            clips.set(parent, box);
            return box;
        }
        const [left, top, right, bottom] = clipFor(el.parentElement);
        const box = [Math.max(left, rect.left), Math.max(top, rect.top), Math.min(right, rect.right), Math.min(bottom, rect.bottom)];
        return box[2] - box[0] >= 2 && box[3] - box[1] >= 2 ? box : null;
    }

    // A few hit tests keep fully covered controls out of both sides of the diff. A
    // pointer-transparent element can still be visible over its hit-tested ancestor.
    function exposed(el, [left, top, right, bottom], style) {
        const points = [[(left + right) / 2, (top + bottom) / 2], [left + 1, top + 1], [right - 1, bottom - 1]];
        return points.some(([x, y]) => {
            const hit = document.elementFromPoint(x, y);
            return hit && (el.contains(hit) || (style.pointerEvents === 'none' && hit.contains(el)));
        });
    }

    function sample() {
        const view = [innerWidth, innerHeight, scrollX, scrollY];
        const viewport = [0, 0, document.scrollingElement?.clientWidth || innerWidth,
            document.scrollingElement?.clientHeight || innerHeight];
        const budget = { left: MAX_ELEMENTS, complete: true };
        const rows = [], scrollers = [], targets = [], clips = new Map();
        let tested = 0;
        for (const { el, key, parentKey, family } of walk(document, 0, budget)) {
            if (scrollers.length < MAX_SCROLLERS && el !== document.scrollingElement && (el.scrollLeft || el.scrollTop)) {
                scrollers.push([key, el.scrollLeft, el.scrollTop]);
            }
            if (tested >= MAX_ROWS) { budget.complete = false; continue; }
            const r = el.getBoundingClientRect();
            if (!r.width || !r.height || r.bottom <= 0 || r.right <= 0 || r.top >= viewport[3] || r.left >= viewport[2]) continue;
            if (!el.checkVisibility({ opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true })) continue;
            const box = clippedBox(el, r, viewport, clips);
            if (!box) continue;
            const style = getComputedStyle(el);
            tested++;
            if (!exposed(el, box, style)) continue;
            // Wire row: identity, parent, sibling family, own content, paint, x, y, width, height.
            rows.push([key, parentKey, family, content(el, style), paint(style), ...[r.x, r.y, r.width, r.height].map(Math.round)]);
            targets.push({ el, box });
        }
        const data = { v: 1, page: location.href, view, rows, scrollers, complete: budget.complete };
        return { data, targets };
    }

    function valid(b) {
        const tuple = (t, n) => Array.isArray(t) && t.length === n && t.every(Number.isFinite);
        return b?.v === 1 && b.page === location.href && tuple(b.view, 4) && typeof b.complete === 'boolean' &&
            Array.isArray(b.rows) && b.rows.length <= MAX_ROWS && b.rows.every(r => tuple(r, 9)) &&
            Array.isArray(b.scrollers) && b.scrollers.length <= MAX_SCROLLERS && b.scrollers.every(s => tuple(s, 3));
    }

    function recoverScroll(b) {
        const pending = new Map(b.scrollers.map(s => [s[0], s]));
        if (pending.size) {
            for (const { el, key } of walk(document, 0, { left: MAX_ELEMENTS })) {
                const s = pending.get(key);
                if (!s) continue;
                el.scrollTo({ left: s[1], top: s[2], behavior: 'instant' });
                pending.delete(key);
                if (!pending.size) break;
            }
        }
        if (scrollX !== b.view[2] || scrollY !== b.view[3]) {
            window.scrollTo({ left: b.view[2], top: b.view[3], behavior: 'instant' });
        }
    }

    function uniqueIndex(rows, keyOf) {
        const index = new Map();
        for (const row of rows) {
            const key = keyOf(row);
            index.set(key, index.has(key) ? null : row);
        }
        return index;
    }

    function changes(before, after, targets) {
        const byKey = uniqueIndex(before.rows, r => r[0]);
        const now = uniqueIndex(after.rows, r => r[0]);
        const signature = r => `${r[2]}/${r[3]}`;
        const byContent = uniqueIndex(before.rows, signature);
        const nowContent = uniqueIndex(after.rows, signature);
        const used = new Set(), pairs = new Map();
        // Reserve unchanged peers before falling back to a structural slot. Inserting a
        // list item mustn't make every following label look edited at its former slot.
        function pair(find) {
            for (const r of after.rows) {
                if (pairs.has(r) || !now.get(r[0])) continue;
                const old = find(r);
                if (old && !used.has(old)) { pairs.set(r, old); used.add(old); }
            }
        }
        pair(r => { const old = byKey.get(r[0]); return old && old[3] === r[3] ? old : null; });
        pair(r => nowContent.get(signature(r)) && byContent.get(signature(r)));
        pair(r => byKey.get(r[0]));

        const comparable = before.view.every((v, i) => Math.abs(v - after.view[i]) <= 1) &&
            JSON.stringify(before.scrollers) === JSON.stringify(after.scrollers);
        const ranks = new Map();
        for (const r of after.rows) {
            if (!now.get(r[0])) continue;
            const old = pairs.get(r);
            if (!old) {
                if (comparable && before.complete) ranks.set(r, 3);
            } else if (old[3] !== r[3] || old[4] !== r[4]) ranks.set(r, 3);
            else if (comparable && r.slice(5).some((v, i) => Math.abs(v - old[5 + i]) > 2)) ranks.set(r, 1);
        }
        if (comparable && after.complete) {
            for (const old of before.rows) {
                const parent = now.get(old[1]);
                if (!used.has(old) && parent) ranks.set(parent, Math.max(2, ranks.get(parent) || 0));
            }
        }
        const area = b => (b[2] - b[0]) * (b[3] - b[1]);
        return after.rows.map((row, i) => ({ ...targets[i], rank: ranks.get(row) || 0 }))
            .filter(t => t.rank).sort((a, b) => b.rank - a.rank || area(a.box) - area(b.box));
    }

    function choose(candidates) {
        const picked = [];
        for (const target of candidates) {
            if (picked.some(p => target.el.contains(p.el) || p.el.contains(target.el))) continue;
            picked.push(target);
            if (picked.length === MAX_MARKS) break;
        }
        return picked;
    }

    function draw(targets) {
        // The iframe is scaled by the board camera. Keep cursors legible in the overview.
        const glyphScale = 1 / Math.max(.2, Math.min(1, Number(viewScale) || 1));
        const host = document.createElement('div');
        host.setAttribute('aria-hidden', 'true');
        host.inert = true;
        host.style.cssText = 'all:initial!important;position:fixed!important;inset:0!important;display:block!important;pointer-events:none!important;contain:strict!important;z-index:2147483647!important';
        const shadow = host.attachShadow({ mode: 'open' });
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(`
            .mark { position:absolute; box-sizing:border-box; border:2px solid var(--ink); border-radius:4px;
                box-shadow:inset 0 0 0 1px white,0 0 0 1px white; pointer-events:none; }
            .mark:nth-child(even) { border-style:dashed; }
            svg { position:absolute; top:1px; left:2px; width:${18 * glyphScale}px; height:${24 * glyphScale}px; fill:var(--ink); stroke:white;
                stroke-width:1.5; stroke-linejoin:round; filter:drop-shadow(0 1px 1px #0009); }
            @keyframes fade { to { opacity:0; } }
            @keyframes approach { from { transform:translate(14px,10px); opacity:.35; } }
            @media (prefers-reduced-motion:no-preference) {
                .mark { animation:fade 240ms ease-out 2160ms forwards; }
                svg { animation:approach 180ms cubic-bezier(.2,.75,.3,1) both; }
            }
            @media (forced-colors:active) { .mark { border-color:Highlight; } svg { fill:Highlight; stroke:Canvas; } }
        `);
        shadow.adoptedStyleSheets = [sheet];
        const colors = ['#075eb9', '#a54308', '#763aa4', '#007561'];
        targets.forEach(({ box: [l, t, r, b] }, i) => {
            const mark = document.createElement('div');
            mark.className = 'mark';
            mark.style.cssText = `--ink:${colors[i]};left:${l}px;top:${t}px;width:${r-l}px;height:${b-t}px`;
            const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
            svg.setAttribute('viewBox', '0 0 16 21');
            const path = document.createElementNS(svg.namespaceURI, 'path');
            path.setAttribute('d', 'M1 1L14 10L8 11L11 18L8 20L5 13L1 17Z');
            svg.append(path);
            mark.append(svg);
            shadow.append(mark);
        });
        root.append(host);
        return host;
    }

    if (action === 'capture') {
        document[active]?.();
        return sample().data;
    }
    if (action !== 'show' || !valid(baseline)) return false;
    document[active]?.();
    recoverScroll(baseline);

    let overlay, frame, timer;
    const listeners = new AbortController();
    function cleanup() {
        cancelAnimationFrame(frame);
        clearTimeout(timer);
        listeners.abort();
        overlay?.remove();
        delete document[active];
    }
    document[active] = cleanup;
    const options = { capture: true, passive: true, signal: listeners.signal };
    window.addEventListener('pagehide', cleanup, options);
    timer = setTimeout(cleanup, 1800); // A hidden WebView may never paint a frame.
    frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => {
            if (location.href !== baseline.page) return cleanup();
            const { data, targets } = sample();
            const marks = choose(changes(baseline, data, targets));
            if (!marks.length) return cleanup();
            overlay = draw(marks);
            clearTimeout(timer);
            timer = setTimeout(cleanup, 2400);
            window.addEventListener('scroll', cleanup, options);
            window.addEventListener('resize', cleanup, options);
        });
    });
    return true;
})
