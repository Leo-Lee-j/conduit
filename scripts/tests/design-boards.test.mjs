// node --test scripts/tests/design-boards.test.mjs (Node 22+, installed Chromium or CHROMIUM_PATH)
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';

const template = await readFile(new URL('../../src/app/design_mode/preview/boards.html', import.meta.url), 'utf8');
const frameRuntime = (await readFile(new URL('../../src/app/design_mode/preview/board-frame.js', import.meta.url), 'utf8'))
    .replace('/*CONDUIT_LIVE*/null', await readFile(new URL('../../src/app/design_mode/preview/live.js', import.meta.url), 'utf8'));
const token = '/*CONDUIT_CONFIG*/null';
const chromium = process.env.CHROMIUM_PATH || [
    `${process.env['ProgramFiles(x86)']}/Microsoft/Edge/Application/msedge.exe`,
    `${process.env.ProgramFiles}/Google/Chrome/Application/chrome.exe`,
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/chromium', '/usr/bin/google-chrome',
].find(existsSync);

async function until(fn, label) {
    for (let i = 0; i < 160; i++) {
        const value = await fn();
        if (value) return value;
        await delay(40);
    }
    assert.fail(`Timed out: ${label}`);
}

async function browser(t) {
    const profile = await mkdtemp(join(resolve(tmpdir()), 'conduit-boards-'));
    const child = spawn(chromium, ['--headless', '--disable-gpu', '--disable-extensions', '--no-first-run',
        '--host-resolver-rules=MAP *.conduit-design.invalid 127.0.0.1', '--no-proxy-server',
        '--no-default-browser-check', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'],
        {stdio: 'ignore', windowsHide: true});
    const exited = once(child, 'exit');
    let socket, send;
    t.after(async () => {
        if (child.exitCode === null && child.signalCode === null) {
            if (socket?.readyState === WebSocket.OPEN) send('Browser.close').catch(() => {});
            else child.kill();
            const timer = setTimeout(() => child.kill(), 3000);
            try { await exited; } finally { clearTimeout(timer); }
        }
        socket?.close();
        assert.equal(dirname(profile), resolve(tmpdir()));
        await rm(profile, {recursive: true, force: true, maxRetries: 6, retryDelay: 150});
    });
    const target = await until(async () => {
        if (child.exitCode !== null) throw Error(`Browser exited: ${child.exitCode}`);
        try {
            const [port] = (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).trim().split(/\r?\n/);
            const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
            return pages.find(p => p.url === 'about:blank');
        } catch { return false; }
    }, 'DevTools ready');
    socket = new WebSocket(target.webSocketDebuggerUrl);
    await once(socket, 'open');
    let id = 0;
    const pending = new Map();
    socket.onmessage = ({data}) => {
        const msg = JSON.parse(data);
        const callback = pending.get(msg.id);
        if (!callback) return;
        pending.delete(msg.id);
        if (msg.error) callback.reject(Error(msg.error.message));
        else callback.resolve(msg.result);
    };
    send = (method, params = {}) => new Promise((resolve, reject) => {
        pending.set(++id, {resolve, reject});
        socket.send(JSON.stringify({id, method, params}));
    });
    async function js(expression) {
        const {result, exceptionDetails} = await send('Runtime.evaluate', {expression, returnByValue: true});
        assert.ok(!exceptionDetails, exceptionDetails?.exception?.description ?? expression);
        return result.value;
    }
    return {send, js};
}

// Each port is a distinct origin. The fixture reports what a frame actually received, and
// lets the test hold a real reload between capture and navigation while additional saves arrive.
async function fixture(t, runtime = false, content = () => 'Prototype action') {
    const server = createServer((req, res) => {
        res.writeHead(200, {'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store'});
        res.end(`<!doctype html><style>body{margin:0} button{width:100vw;height:100vh}</style>
            <button>${content()}</button><script>${runtime === true ? frameRuntime : ''}</script><script>
            const send = data => parent.postMessage(data, '*');
            const note = (what, fields={}) => send({observed:what,...fields});
            document.querySelector('button').onclick = () => note('clicked');
            onmessage = ({source, origin, data}) => {
                if (source !== parent || origin !== 'null') return;
                if (data.type === 'emit') send(data.message);
                else if (data.type === 'navigate') location.reload();
                else if (data.type === 'focus') document.querySelector('button').focus();
                else if (data.type === 'probe') note('state', {cursor:document.documentElement.style.cursor});
                else note(data.type, {id:data.id, paths:data.paths, baseline:data.baseline, width:innerWidth});
            };
            onload = () => { ${runtime ? '' : "send({type:'conduit-frame-ready'});"} note('loaded'); };
            </script>`);
    });
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    t.after(() => { server.closeAllConnections(); server.close(); });
    return `http://${runtime ? 'test.conduit-design.invalid' : '127.0.0.1'}:${server.address().port}`;
}

test('host config has a single insertion point', () => assert.equal(template.split(token).length, 2));

test('about:blank canvas with isolated live boards', {skip: !chromium && 'Chromium unavailable', timeout: 60000}, async t => {
    const a = await fixture(t), b = await fixture(t);
    const {send, js} = await browser(t);
    const resize = async width => {
        await send('Emulation.setDeviceMetricsOverride', {width, height: 760, deviceScaleFactor: 1, mobile: false});
        // Chromium updates innerWidth before delivering resize and painting the new camera.
        await send('Runtime.evaluate', {expression:'new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))', awaitPromise:true});
    };
    await resize(1180);
    const config = {boards: [{name: 'A <1>', url: a}, {name: 'B', url: b, width: 640}, {name:'C', url:null}],
        selected: 0, mobile: false, lang: 'zh', dark: true};
    const probe = `<script>window.messages = []; window.events = []; window.chrome ??= {};
        chrome.webview = {postMessage: value => messages.push(value)};
        addEventListener('message', e => { if(e.data?.observed) events.push({...e.data, origin:e.origin}) });
        window.framesHere = () => [...document.querySelectorAll('iframe')];
        window.toFrame = (i, data) => framesHere()[i].contentWindow.postMessage(data, new URL(framesHere()[i].src).origin);
        window.rect = (sel,i=0) => document.querySelectorAll(sel)[i].getBoundingClientRect().toJSON();</script>`;
    const {frameTree} = await send('Page.getFrameTree');
    const html = template.replace('<head>', () => '<head>' + probe).replace(token, () => JSON.stringify(config).replaceAll('<', '\\u003c'));
    await send('Page.setDocumentContent', {frameId: frameTree.frame.id, html});
    const wait = expression => until(() => js(expression), expression);
    const observed = (origin, type) => `events.filter(e => e.origin === ${JSON.stringify(origin)} && e.observed === '${type}')`;
    const emit = (i, message) => js(`toFrame(${i},{type:'emit',message:${JSON.stringify(message)}})`);
    async function mouse(type, x, y) {
        return send('Input.dispatchMouseEvent', {type, x, y, ...(type === 'mouseMoved' ? {} : {button:'left', clickCount:1})});
    }
    async function click(selector, i = 0) {
        const r = await js(`rect('${selector}',${i})`), x = r.x + r.width / 2, y = r.y + r.height / 2;
        await mouse('mousePressed', x, y); await mouse('mouseReleased', x, y);
    }
    await wait(`events.filter(e=>e.observed === 'loaded').length === 2`);
    await t.test('sandbox, localized placeholder, first click selects, second click reaches prototype', async () => {
        assert.deepEqual(await js(`[location.href, globalThis.origin, document.documentElement.lang,
            document.documentElement.className, framesHere().length, document.querySelector('.missing').textContent,
            document.querySelector('.name').textContent, framesHere()[0].sandbox.value]`),
            ['about:blank','null','zh-CN','dark',2,'预览文件缺失','A <1>','allow-scripts allow-same-origin allow-forms']);
        assert.equal(await js(`events.some(e => e.observed === 'conduit-show-changes')`), false);
        await click('.surface', 1);
        assert.deepEqual(await js('messages'), ['conduit-canvas-ready', 'conduit-board:1']);
        assert.equal(await js(`${observed(b,'clicked')}.length`), 0);
        await click('.surface', 1);
        await wait(`${observed(b,'clicked')}.length === 1`);
        await js(`conduitBoards.select(0); conduitBoards.select(-1); conduitBoards.select(1)`);
        assert.deepEqual(await js('messages'), ['conduit-canvas-ready', 'conduit-board:1']);
    });
    await t.test('annotation accepts only the selected source and configured origin', async () => {
        await js('conduitBoards.annotate()');
        await wait(`${observed(b,'conduit-annotate')}.length === 1`);
        const id = await js(`${observed(b,'conduit-annotate')}[0].id`);
        await emit(0, {type:'conduit-annotation', id, text:'inactive'});
        await js(`for (const [source, origin] of [[framesHere()[0].contentWindow,'${b}'],[framesHere()[1].contentWindow,'${a}'],[window,'${b}']]) {
            dispatchEvent(new MessageEvent('message',{source,origin,data:{type:'conduit-annotation',id:${id},text:'wrong sender'}}));
        }`);
        await emit(1, {type:'conduit-annotation',id: id + 1,text:'old request'});
        await emit(1, {type:'conduit-annotation',id,text:'button: Preview'});
        await wait(`messages.includes('conduit-select:button: Preview')`);
        await emit(1, {type:'conduit-annotation',id,text:'replayed request'});
        await emit(1, {type:'conduit-annotation',text:'no active request'});
        assert.deepEqual(await js('messages'), ['conduit-canvas-ready', 'conduit-board:1','conduit-select:button: Preview']);
    });
    await t.test('unselected reload, queued rapid saves, bounded one-shot baseline', async () => {
        await js(`conduitBoards.refresh([0,0,2,99], ['index.html']); conduitBoards.refresh([1])`);
        await wait(`${observed(a,'conduit-reload')}.length === 1 && ${observed(b,'conduit-reload')}.length === 1`);
        assert.deepEqual(await js(`${observed(a,'conduit-reload')}[0].paths`), ['index.html']);
        assert.equal(await js(`${observed(b,'conduit-reload')}[0].paths`), null);
        await emit(0, {type:'conduit-before-reload',baseline:{revision:1}});
        await wait(`${observed(a,'conduit-reload-now')}.length === 1`);
        await js(`conduitBoards.refresh([0], ['a.css']); conduitBoards.refresh([0], ['a.css','b.css']); toFrame(0,{type:'navigate'})`);
        await wait(`${observed(a,'conduit-reload')}.length === 2`);
        assert.deepEqual(await js(`${observed(a,'conduit-reload')}[1].paths`), ['a.css','b.css']);
        assert.deepEqual(await js(`${observed(a,'conduit-show-changes')}.map(e=>e.baseline)`), [{revision:1}]);
        await emit(0, {type:'conduit-frame-ready'});
        // A multibyte baseline fits in 192K UTF-16 code units but exceeds the UTF-8 limit.
        await js(`toFrame(0,{type:'emit',message:{type:'conduit-before-reload',baseline:{s:'中'.repeat(65536)}}})`);
        await wait(`${observed(a,'conduit-reload-now')}.length === 2`);
        await js(`conduitBoards.refresh([0], ['x.css']); conduitBoards.refresh([0]); conduitBoards.refresh([0], ['y.css']); toFrame(0,{type:'navigate'})`);
        await wait(`${observed(a,'conduit-reload')}.length === 3`);
        assert.equal(await js(`${observed(a,'conduit-reload')}[2].paths`), null);
        assert.equal(await js(`${observed(a,'conduit-show-changes')}.length`), 1);
    });
    await t.test('camera, pan over selected iframe, focus, responsive width and narrow fit', async () => {
        await click('#panTool');
        const r = await js(`rect('.surface',1)`), x = r.x + 20, y = r.y + 20;
        const before = await js(`rect('.surface',1).x`);
        await mouse('mousePressed',x,y); await mouse('mouseMoved',x + 60,y + 15); await mouse('mouseReleased',x + 60,y + 15);
        assert.ok(Math.abs((await js(`rect('.surface',1).x`)) - before - 60) < 1);
        const previousY = await js(`rect('.surface',1).y`);
        await send('Input.dispatchMouseEvent', {type:'mouseWheel', x:x+60, y:y+15, deltaX:0, deltaY:32});
        await wait(`Math.abs(rect('.surface',1).y - (${previousY} - 32)) < 1`);
        await js('conduitBoards.annotate()');
        assert.equal(await js(`document.querySelector('#selectTool').getAttribute('aria-pressed')`), 'true');
        await click('.name',0);
        await click('#focusBoard');
        assert.equal(await js(`framesHere()[0].offsetWidth`), 1280);
        await js('conduitBoards.viewport(true)');
        assert.equal(await js(`framesHere()[0].offsetWidth`), 390);
        await js('conduitBoards.viewport(false)');
        await click('#fitAll');
        assert.deepEqual(await js(`framesHere().map(f=>f.offsetWidth)`), [1280,640]);
        await resize(320);
        await wait(`rect('.surface',2).right <= innerWidth && rect('#tools').right <= rect('#zoomTools').left`);
        assert.ok(await js(`[...document.querySelectorAll('.board')].every(el => {
            const r=el.getBoundingClientRect(); return r.width>0 && r.left>=0 && r.right<=innerWidth && r.bottom < rect('footer').top;
        })`));
        const oldWidth = await js(`rect('.surface').width`);
        await click('#plus');
        assert.ok(await js(`rect('.surface').width > ${oldWidth}`));
        await js(`document.querySelector('#canvas').focus()`);
        await send('Input.dispatchKeyEvent',{type:'keyDown',key:'1',code:'Digit1'});
        await send('Input.dispatchKeyEvent',{type:'keyUp',key:'1',code:'Digit1'});
        assert.ok(Math.abs((await js(`rect('.surface').width`)) - oldWidth) < 1);
        assert.equal(await js(`events.filter(e=>e.observed==='loaded').length`), 4);
    });
    await t.test('zooming out keeps board labels clear of the row above', async () => {
        await resize(790);
        await click('#fitAll');
        const gap = "rect('.name',2).top - rect('.surface',0).bottom";
        assert.ok(await js(gap) >= 7);
        for (const action of ['minus','minus','minus','minus','minus','plus','plus']) {
            await click('#' + action);
            assert.ok(await js(gap) >= 7, 'leave a gap above the next label');
        }
    });
    await t.test('focus and zoom preserve responsive layout; manual resize preserves the camera center', async () => {
        await resize(1180);
        await wait('innerWidth === 1180');
        await js('conduitBoards.select(0); conduitBoards.viewport(false)');
        await click('#fitAll');
        const widths = await js('framesHere().map(f=>f.offsetWidth)');
        const loads = await js(`events.filter(e=>e.observed==='loaded').length`);
        await click('#focusBoard');
        assert.equal(await js('framesHere()[0].offsetWidth'), widths[0]);
        await click('#fitAll');
        await click('#plus');
        const cameraPoint = `(function(){ const r=rect('.surface'); const s=r.width/framesHere()[0].offsetWidth;
            return [(innerWidth/2-r.x)/s,(innerHeight/2-r.y)/s,s]; })()`;
        const before = await js(cameraPoint);
        await resize(880);
        await wait('innerWidth === 880');
        const after = await js(cameraPoint);
        after.forEach((value, i) => assert.ok(Math.abs(value - before[i]) < .1));
        assert.deepEqual(await js('framesHere().map(f=>f.offsetWidth)'), widths);
        assert.equal(await js(`events.filter(e=>e.observed==='loaded').length`), loads);
    });
    await t.test('append preserves existing frames, selection and the manual camera', async () => {
        const c = await fixture(t);
        await js('conduitBoards.select(1); window.originalFrame = framesHere()[1]; window.originalWindow = originalFrame.contentWindow');
        const before = await js(`rect('.surface',1)`);
        const loads = await js(`events.filter(e=>e.observed==='loaded').length`);
        const specs = [...config.boards, {name:'D',url:c}];
        specs[1] = {...specs[1], name:'other/B'};
        const append = start => js(`conduitBoards.append(${start},${JSON.stringify(specs)})`);
        assert.equal(await append(2), false);
        assert.equal(await append(3), true);
        await wait(`${observed(c,'loaded')}.length===1`);
        assert.equal(await append(3), false);
        assert.equal(await js(`events.filter(e=>e.observed==='loaded').length`), loads + 1);
        assert.deepEqual(await js(`[framesHere()[1] === originalFrame, framesHere()[1].contentWindow === originalWindow,
            framesHere()[1].title, document.querySelectorAll('.name')[1].textContent,
            document.querySelectorAll('.name')[1].getAttribute('aria-pressed')]`), [true,true,'other/B','other/B','true']);
        const after = await js(`rect('.surface',1)`);
        for (const key of ['x','y','width','height']) assert.ok(Math.abs(after[key] - before[key]) < 1, key);
        await js('conduitBoards.select(3); conduitBoards.refresh([3])');
        await wait(`${observed(c,'conduit-reload')}.length===1`);
    });
});

test('snapshot canvas supports view controls and feedback without live updates',
    {skip: !chromium && 'Chromium unavailable', timeout: 60000}, async t => {
    const a = await fixture(t, 'preload');
    const {send, js} = await browser(t);
    await send('Page.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', {source: frameRuntime});
    await send('Emulation.setDeviceMetricsOverride', {width: 1180, height: 760, deviceScaleFactor: 1, mobile: false});
    const boards = [{name:'Saved revision',url:a}];
    const probe = `<script>window.messages=[]; window.events=[]; window.chrome ??= {};
        chrome.webview={postMessage:value=>messages.push(value)};
        addEventListener('message',e=>events.push(e.data));</script>`;
    const {frameTree} = await send('Page.getFrameTree');
    await send('Page.setDocumentContent', {frameId:frameTree.frame.id, html:template.replace('<head>', '<head>'+probe)
        .replace(token, JSON.stringify({boards, snapshot:true}))});
    await until(() => js(`events.some(e=>e.type==='conduit-frame-ready')`), 'snapshot ready');
    assert.equal(await js(`conduitBoards.append(1,${JSON.stringify([...boards, ...boards])})`), false);
    await js(`conduitBoards.refresh([0]); conduitBoards.viewport(true); document.querySelector('#fitAll').click()`);
    assert.equal(await js(`document.querySelector('iframe').offsetWidth`), 390);
    const width = await js(`document.querySelector('iframe').getBoundingClientRect().width`);
    await js(`document.querySelector('#plus').click()`);
    assert.ok(await js(`document.querySelector('iframe').getBoundingClientRect().width > ${width}`));
    await js(`document.querySelector('#focusBoard').click(); conduitBoards.annotate()`);
    const {x,y} = await js(`(() => {const r=document.querySelector('iframe').getBoundingClientRect(); return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
    const point = {x,y,button:'left',clickCount:1};
    await send('Input.dispatchMouseEvent',{type:'mousePressed',...point});
    await send('Input.dispatchMouseEvent',{type:'mouseReleased',...point});
    await until(() => js(`messages.includes('conduit-select:button: Prototype action')`), 'snapshot feedback');
    assert.deepEqual(await js(`[document.querySelectorAll('iframe').length,
        events.filter(e=>e.observed==='loaded').length, events.some(e=>e.type==='conduit-before-reload')]`), [1,1,false]);
});

test('preloaded frame refreshes saved HTML and paints real change cursors',
    {skip: !chromium && 'Chromium unavailable', timeout: 60000}, async t => {
    let text = 'Before save';
    const a = await fixture(t, 'preload', () => text);
    const {send, js} = await browser(t);
    await send('Page.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', {source: frameRuntime + `
        if (window !== top) addEventListener('load', () => {
            new MutationObserver(() => {
                const count = [...document.documentElement.children].reduce((n, el) => n + (el.shadowRoot?.querySelectorAll('.mark').length || 0), 0);
                if (count) {
                    const glyph = [...document.documentElement.children].find(el=>el.shadowRoot)?.shadowRoot.querySelector('svg');
                    parent.postMessage({observed:'marks',count,text:document.querySelector('button').textContent,glyphWidth:glyph.getBoundingClientRect().width}, '*');
                }
            }).observe(document.documentElement, {childList:true});
        });`});
    await send('Emulation.setDeviceMetricsOverride', {width: 1180, height: 900, deviceScaleFactor: 1, mobile: false});
    const config = {boards:[{name:'A',url:a}],selected:0};
    const probe = `<script>window.events=[];window.chrome??={};chrome.webview={postMessage:m=>events.push(m)};
        addEventListener('message',e=>events.push(e.data));</script>`;
    // Match native Navigate(about:blank) + ExecuteScript(document.write), rather than embedding the runtime in the fixture.
    const html = template.replace('<head>', '<head>' + probe).replace(token, () => JSON.stringify(config));
    await js(`document.open();document.write(${JSON.stringify(html)});document.close()`);
    await until(() => js(`events.some(e=>e.type==='conduit-frame-ready')`), 'native-style frame ready');
    assert.equal(await js(`events.filter(e=>e==='conduit-canvas-ready').length`), 1);
    text = 'After save';
    await js(`conduitBoards.refresh([0], [''])`);
    await until(() => js(`events.some(e=>e.observed==='marks' && e.text==='After save' && e.count>=1 && e.count<=4)`), 'saved HTML and visible change cursor');
    const glyph = await js(`events.find(e=>e.observed==='marks').glyphWidth`);
    const zoom = await js(`document.querySelector('iframe').getBoundingClientRect().width / document.querySelector('iframe').offsetWidth`);
    assert.ok(glyph * zoom >= 17, `cursor remains visible at ${zoom}: ${glyph}`);
    assert.equal(await js(`document.querySelectorAll('iframe').length`), 1);
});

test('real frame feedback cancels across board, tool, viewport and reload changes',
    {skip: !chromium && 'Chromium unavailable', timeout: 60000}, async t => {
    const a = await fixture(t, 'preload'), b = await fixture(t, 'preload');
    const {send, js} = await browser(t);
    await send('Page.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', {source: frameRuntime});
    await send('Emulation.setDeviceMetricsOverride', {width: 1180, height: 760, deviceScaleFactor: 1, mobile: false});
    const config = {boards: [{name:'A', url:a}, {name:'B', url:b}], selected:0, mobile:true};
    const probe = `<script>window.messages=[]; window.events=[]; window.chrome ??= {};
        chrome.webview={postMessage: value=>messages.push(value)};
        addEventListener('message', e=>{if(e.data?.observed) events.push({...e.data,origin:e.origin})});
        window.toFrame=(i,data)=>{const f=document.querySelectorAll('iframe')[i]; f.contentWindow.postMessage(data,new URL(f.src).origin)};</script>`;
    const {frameTree} = await send('Page.getFrameTree');
    await send('Page.setDocumentContent', {frameId:frameTree.frame.id,
        html:template.replace('<head>','<head>'+probe).replace(token,JSON.stringify(config))});
    const wait = expression => until(() => js(expression), expression);
    const observed = (origin, type) => `events.filter(e=>e.origin===${JSON.stringify(origin)} && e.observed==='${type}')`;
    async function click(selector, index=0) {
        const r=await js(`document.querySelectorAll('${selector}')[${index}].getBoundingClientRect().toJSON()`);
        const point={x:r.x+r.width/2,y:r.y+r.height/2,button:'left',clickCount:1};
        await send('Input.dispatchMouseEvent',{type:'mousePressed',...point});
        await send('Input.dispatchMouseEvent',{type:'mouseReleased',...point});
    }
    const cursor = async expected => until(async () => {
        await js(`toFrame(0,{type:'probe'})`);
        return await js(`${observed(a,'state')}.at(-1)?.cursor === '${expected}'`);
    }, `cursor ${expected}`);
    await wait(`events.filter(e=>e.observed==='loaded').length===2`);
    await js('conduitBoards.annotate()');
    await cursor('crosshair');
    await click('.name',1);
    await cursor('');
    await click('.name',0);
    await click('.surface',0);
    await wait(`${observed(a,'clicked')}.length===1`);
    assert.equal(await js(`messages.filter(m=>m.startsWith('conduit-select:')).length`),0);

    await js('conduitBoards.annotate()');
    await cursor('crosshair');
    await click('#panTool');
    await cursor('');
    await click('#selectTool');
    await click('.surface',0);
    await wait(`${observed(a,'clicked')}.length===2`);

    await js('conduitBoards.annotate()');
    await cursor('crosshair');
    await js('conduitBoards.viewport(false)');
    await cursor('');
    await js('conduitBoards.annotate()');
    await cursor('crosshair');
    await js(`toFrame(0,{type:'focus'})`);
    await wait(`document.activeElement === document.querySelector('iframe')`);
    await send('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape'});
    await send('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape'});
    await cursor('');

    await js('conduitBoards.annotate()');
    await cursor('crosshair');
    await js('conduitBoards.refresh([0])');
    await wait(`${observed(a,'loaded')}.length===2`);
    await cursor('');
    await click('.surface',0);
    await wait(`${observed(a,'clicked')}.length===3`);
    assert.equal(await js(`messages.filter(m=>m.startsWith('conduit-select:')).length`),0);
    await js('conduitBoards.annotate()');
    await cursor('crosshair');
    await click('.surface',0);
    await wait(`messages.filter(m=>m.startsWith('conduit-select:')).length===1`);
    await cursor('');
    assert.equal(await js(`${observed(a,'clicked')}.length`),3);
    assert.equal(await js(`messages.find(m=>m.startsWith('conduit-select:'))`),'conduit-select:button: Prototype action');
});
