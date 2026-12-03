// Installed by WebView2 before loading a local design page. The outer canvas owns
// navigation state and holds the one-shot baseline across this frame's reload.
(() => {
    if (window === top || parent !== top || !location.hostname.endsWith('.conduit-design.invalid')) return;
    const live = /*CONDUIT_LIVE*/null;
    const send = (type, data = {}) => parent.postMessage({ type, ...data }, '*'); // about:blank has an opaque origin
    let cancelPick, pickId, reloading = false;
    function used(paths) {
        if (!Array.isArray(paths)) return true;
        // Increase buffer size to avoid missing resources in large pages.
        try { performance.setResourceTimingBufferSize(1000); } catch {}
        const urls = [location.href, ...performance.getEntriesByType('resource').map(r => r.name)];
        const changed = new Set(paths.map(p => p.toLowerCase()));
        return urls.some(raw => {
            try { const u = new URL(raw); return u.origin === location.origin && changed.has(decodeURIComponent(u.pathname.slice(1)).toLowerCase()); }
            catch { return false; }
        });
    }
    function annotate(id) {
        cancelPick?.();
        if (reloading || !Number.isSafeInteger(id)) return;
        pickId = id;
        const events = new AbortController(), before = document.documentElement.style.cursor;
        document.documentElement.style.cursor = 'crosshair';
        cancelPick = () => {
            events.abort(); document.documentElement.style.cursor = before; cancelPick = null;
            send('conduit-annotation-cancelled', {id});
        };
        const options = {capture:true, signal:events.signal};
        document.addEventListener('keydown', e => { if (e.key === 'Escape') cancelPick(); }, options);
        document.addEventListener('click', e => {
            e.preventDefault(); e.stopImmediatePropagation();
            const el = e.target.closest?.('*');
            if (el) send('conduit-annotation', {id, text:(el.localName + (el.id ? '#' + el.id : '') + ': ' + (el.innerText || el.getAttribute('aria-label') || '').trim().slice(0,300)).slice(0,480)});
            cancelPick();
        }, options);
    }
    addEventListener('message', event => {
        if (event.source !== parent || event.origin !== 'null' || !event.data) return;
        const {type, paths, baseline, id, scale} = event.data;
        if (type === 'conduit-annotate') annotate(id);
        if (type === 'conduit-cancel-annotation' && id === pickId) cancelPick?.();
        if (type === 'conduit-reload' && !reloading && used(paths)) {
            reloading = true;
            cancelPick?.();
            let snapshot = null;
            try { snapshot = live('capture'); } finally { send('conduit-before-reload', {baseline:snapshot}); }
        }
        if (type === 'conduit-reload-now' && reloading) location.reload();
        if (type === 'conduit-show-changes' && baseline) live('show',baseline,scale);
    });
    addEventListener('load', () => send('conduit-frame-ready'), {once:true});
})();
