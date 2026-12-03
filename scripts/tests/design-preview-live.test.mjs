// node --test scripts/tests/design-preview-live.test.mjs (Node 22+, installed Chromium/Edge)
// Set CHROMIUM_PATH to select a different browser. No npm packages or WebView2 host required.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';

const live = await readFile(new URL('../../src/app/design_mode/preview/live.js', import.meta.url), 'utf8');
const chromium = process.env.CHROMIUM_PATH || [
    `${process.env['ProgramFiles(x86)']}/Microsoft/Edge/Application/msedge.exe`,
    `${process.env.ProgramFiles}/Google/Chrome/Application/chrome.exe`,
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/chromium', '/usr/bin/google-chrome',
].find(existsSync);

async function browser(t) {
    const profile = await mkdtemp(join(resolve(tmpdir()), 'conduit-live-test-'));
    const child = spawn(chromium, ['--headless', '--disable-gpu', '--disable-extensions', '--no-first-run',
        '--no-default-browser-check', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'],
        { stdio: 'ignore', windowsHide: true });
    const exited = once(child, 'exit');
    let socket, send;
    t.after(async () => {
        if (child.exitCode === null && child.signalCode === null) {
            if (send && socket.readyState === WebSocket.OPEN) send('Browser.close').catch(() => {});
            else child.kill();
            const timeout = setTimeout(() => child.kill(), 3000);
            try { await exited; } finally { clearTimeout(timeout); }
        }
        socket?.close();
        assert.equal(dirname(profile), resolve(tmpdir()));
        await rm(profile, { recursive: true, force: true, maxRetries: 6, retryDelay: 150 });
    });
    let page;
    for (let i = 0; i < 150 && !page; i++) {
        if (child.exitCode !== null) throw new Error(`Browser exited with ${child.exitCode}`);
        try {
            const port = (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0].trim();
            const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
            page = targets.find(target => target.url === 'about:blank');
        } catch { /* DevTools has not started yet. */ }
        if (!page) await delay(100);
    }
    assert.ok(page, 'DevTools page available');
    socket = new WebSocket(page.webSocketDebuggerUrl);
    await once(socket, 'open');
    const pending = new Map();
    let id = 0, loaded;
    socket.onmessage = ({ data }) => {
        const msg = JSON.parse(data);
        if (msg.method === 'Page.loadEventFired') loaded?.();
        if (pending.has(msg.id)) {
            const { resolve, reject } = pending.get(msg.id);
            pending.delete(msg.id);
            if (msg.error) reject(new Error(msg.error.message));
            else resolve(msg.result);
        }
    };
    send = (method, params = {}) => new Promise((resolve, reject) => {
        pending.set(++id, { resolve, reject });
        socket.send(JSON.stringify({ id, method, params }));
    });
    await send('Page.enable');
    return {
        send,
        async navigate(url) {
            const load = new Promise(resolve => { loaded = resolve; });
            if (url) await send('Page.navigate', { url });
            else await send('Page.reload', { ignoreCache: true });
            await load;
        },
        async evaluate(expression) {
            const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
            assert.equal(exceptionDetails, undefined, result.description);
            return result.value;
        },
    };
}

const html = contents => `<!doctype html><style>
    body { margin:0; height:2400px; } main { margin-top:800px; }
    button, label, output, b { display:inline-block; box-sizing:border-box; width:80px; height:30px; }
    #panel { overflow:auto; height:70px; width:300px; } #pad { height:100px; }
</style><main>${contents}</main><script>
    window.eventsSeen = []; for (const type of ['mousemove','click','keydown'])
        document.addEventListener(type, e => eventsSeen.push([e.type, e.target.id, e.isTrusted]), true);
    history.scrollRestoration = 'manual';
</script>`;
const original = `<button id="text">Before</button><label id="attr" title="first">Label</label>
    <output id="paint">Color</output><b id="moved">Location</b>
    <div id="panel"><div id="pad"></div><button id="nested">Nested</button><div id="pad2" style="height:180px"></div></div>
    <div hidden>Hidden</div>`;
const edited = original.replace('Before', 'After').replace('first', 'second')
    .replace('id="paint"', 'id="paint" style="color:navy"').replace('id="moved"', 'id="moved" style="transform:translateX(15px)"');
const marks = `Array.from(document.documentElement.lastElementChild?.shadowRoot?.children || [], mark => {
    const box = mark.getBoundingClientRect();
    return { id:document.elementFromPoint(box.x+4, box.y+4)?.id, color:getComputedStyle(mark).borderTopColor,
        animation:getComputedStyle(mark).animationName, glyph:!!mark.querySelector('svg') };
})`;
const painted = 'new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve))))';

test('working-copy live cursors in Chromium', { skip: !chromium && 'Set CHROMIUM_PATH to run', timeout: 60000 }, async t => {
    let body = html(original);
    const server = createServer((_, res) => {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' });
        res.end(body);
    });
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    t.after(() => server.close());
    const url = `http://127.0.0.1:${server.address().port}/preview`;
    const { send, navigate, evaluate } = await browser(t);
    const capture = () => evaluate(`(${live})("capture")`);
    const show = baseline => evaluate(`(${live})("show", JSON.parse(${JSON.stringify(JSON.stringify(baseline))}))`);
    const setPage = async contents => { body = html(contents); await navigate(url); };
    const scroll = () => evaluate(`window.scrollTo(0, 780); panel.scrollTop=91; ${painted}`);

    await t.test('unchanged reload recovers window and nested scroll without markers', async () => {
        await setPage(original);
        await scroll();
        const before = await capture();
        assert.ok(!JSON.stringify(before).includes('Before'));
        body = html(original.replace('Hidden', 'Still hidden'));
        await navigate();
        await evaluate('window.scrollTo(0, 0); panel.scrollTop=0');
        assert.equal(await show(before), true);
        await evaluate(painted);
        assert.deepEqual(await evaluate('[scrollY, panel.scrollTop]'), [780, 91]);
        assert.deepEqual(await evaluate(marks), []);
    });

    await t.test('four real differences, annotation hit testing and keyboard focus', async () => {
        await setPage(original);
        await scroll();
        const before = await capture();
        body = html(edited);
        await navigate();
        await evaluate(`document.querySelector('#text').focus({ preventScroll:true });
            window.picked = ''; document.addEventListener('click', e => { picked=e.target.id; e.preventDefault(); }, {capture:true, once:true})`);
        assert.equal(await show(before), true);
        await evaluate(painted);
        const found = await evaluate(marks);
        assert.deepEqual(found.map(m => m.id).sort(), ['attr', 'moved', 'paint', 'text']);
        assert.equal(new Set(found.map(m => m.color)).size, 4);
        assert.ok(found.every(m => m.glyph && m.animation === 'fade'));
        assert.deepEqual(await evaluate(`[document.activeElement.id, eventsSeen, document.documentElement.lastElementChild.inert,
            document.documentElement.lastElementChild.getAttribute('aria-hidden')]`), ['text', [], true, 'true']);
        const point = await evaluate(`(() => { const r=text.getBoundingClientRect(); return {x:r.x+4,y:r.y+4}; })()`);
        await send('Input.dispatchMouseEvent', { ...point, type:'mousePressed', button:'left', clickCount:1 });
        await send('Input.dispatchMouseEvent', { ...point, type:'mouseReleased', button:'left', clickCount:1 });
        assert.equal(await evaluate('picked'), 'text');
        for (const type of ['keyDown','keyUp']) await send('Input.dispatchKeyEvent', { type, key:'Tab', code:'Tab', windowsVirtualKeyCode:9 });
        assert.equal(await evaluate('document.activeElement.id'), 'nested');
        await delay(2500);
        assert.deepEqual(await evaluate(marks), []);
    });

    await t.test('reduced motion, cancellation during rapid reloads, full URL guard', async () => {
        await setPage(edited);
        await scroll();
        await send('Emulation.setEmulatedMedia', { features:[{ name:'prefers-reduced-motion', value:'reduce' }] });
        const before = await capture();
        body = html(original);
        await navigate();
        await evaluate(`history.replaceState(null, '', '?another#route'); window.scrollTo(0,0); panel.scrollTop=0`);
        assert.equal(await show(before), false);
        assert.deepEqual(await evaluate('[scrollY, panel.scrollTop]'), [0,0]);
        await evaluate(`history.replaceState(null, '', '/preview')`);
        assert.equal(await show({ ...before, rows:[[]] }), false);
        assert.equal(await show(before), true);
        await capture(); // cancel pending work before it is painted
        await evaluate(painted);
        assert.deepEqual(await evaluate(marks), []);
        await show(before);
        await evaluate(painted);
        const found = await evaluate(marks);
        assert.equal(found.length, 4);
        assert.ok(found.every(m => m.animation === 'none'));
        await evaluate(`panel.scrollTop+=5; ${painted}`);
        assert.deepEqual(await evaluate(marks), []);
    });

    await t.test('covered, clipped, transparent and reformatted text produces no cursor', async () => {
        const fixture = `<section style="position:relative;width:200px;height:40px">
            <button id="under">Before</button><div style="position:absolute;inset:0;background:white"></div></section>
            <div style="overflow:hidden;height:20px"><span style="display:block;margin-top:30px">Before</span></div>
            <button style="opacity:0">Before</button><button>Two words</button>`;
        await setPage(fixture);
        await evaluate('window.scrollTo(0,780)');
        const before = await capture();
        body = html(fixture.replaceAll('Before', 'After').replace('Two words', '\n Two \n   words  '));
        await navigate();
        await show(before);
        await evaluate(painted);
        assert.deepEqual(await evaluate(marks), []);
    });

    await t.test('anonymous sibling insertion and deletion preserve other text identities', async () => {
        await setPage('<section><button>A</button><button>B</button></section>');
        await evaluate('window.scrollTo(0,780)');
        const before = await capture();
        body = html('<section><button>X</button><button>A</button><button>B</button></section>');
        await navigate();
        await show(before);
        await evaluate(painted);
        assert.equal(await evaluate(`document.documentElement.lastElementChild.shadowRoot.firstChild.style.left`), '0px');
        const added = await capture(); // removes live overlay synchronously
        body = html('<section><button>A</button><button>B</button></section>');
        await navigate();
        await show(added);
        await evaluate(painted);
        assert.ok((await evaluate(marks)).length > 0);
    });

    await t.test('large DOM and oversized text yield bounded payload and at most four marks', async () => {
        const buttons = text => '<section>' + `<button>${text}</button>`.repeat(1800) + '</section>';
        await setPage(buttons('abc'.repeat(200)));
        await evaluate('window.scrollTo(0,780)');
        const before = await capture();
        assert.equal(before.complete, false);
        assert.ok(before.rows.length <= 180);
        assert.ok(JSON.stringify(before).length < 24000);
        body = html(buttons('xyz'));
        await navigate();
        await show(before);
        await evaluate(painted);
        assert.equal((await evaluate(marks)).length, 4);
    });
});
