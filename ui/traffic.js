// This bundle shares the editor's DOM helpers; no external page or network dependency.
;(() => {
  const trigger = $('open-traffic');
  const dialog = element('dialog');
  dialog.id = 'traffic-dialog';
  dialog.setAttribute('aria-label', '流量工作台');
  document.body.append(dialog);

  const controls = (className, ...children) => {
    const node = element('div', className);
    node.append(...children);
    return node;
  };
  const field = (id, label, placeholder, type = 'text') => {
    const input = element('input');
    input.id = id;
    input.setAttribute('aria-label', label);
    input.placeholder = placeholder;
    input.type = type;
    input.autocomplete = 'off';
    input.spellcheck = false;
    return input;
  };
  const action = (text, cls, fn, symbol) => {
    const btn = button(text, cls, () => perform(fn, btn), symbol);
    return btn;
  };
  const names = {proxy: '本机代理', har: 'HAR', pcap: 'PCAP', pcapng: 'PCAPNG', wirefin: 'Wirefin'};
  const source = element('select');
  source.setAttribute('aria-label', '流量来源');
  source.append(new Option('所有来源', ''), ...Object.entries(names).map(([value, label]) => new Option(label, value)));
  const search = field('traffic-search', '搜索会话', '搜索地址、协议或方法', 'search');
  const status = field('traffic-code', 'HTTP 状态码', '状态码', 'number');
  const minimum = field('traffic-min-ms', '最小耗时', '耗时 ≥ ms', 'number');
  const summary = element('div', 'traffic-summary');
  const list = element('div', 'traffic-list');
  const details = element('div', 'traffic-detail');
  const empty = element('p', 'traffic-blank', '点击会话查看详情');
  details.append(empty);
  const picked = new Set();
  const file = field('traffic-file', '导入本地文件', '', 'file');
  file.accept = '.har,.pcap,.pcapng';
  file.hidden = true;
  let address, proxyUrl, next, selected, poll, debounce, livePoll, revision = 0;
  let visible = [];

  const origin = field('traffic-origin', '授权目标 Origin', '单个授权目标，如 http://127.0.0.1:8080');
  const proxyState = element('span', 'traffic-light', '已关闭');
  const proxyToggle = action('启动代理', 'primary', async () => {
    if (address) {
      await call('traffic_proxy_stop');
      proxyUrl = null;
    } else {
      const start = await call('traffic_proxy_start', {origin: origin.value.trim()});
      proxyUrl = start.proxy_url;
      address = start.proxy.address;
    }
    await load();
  });
  proxyToggle.id = 'traffic-toggle';
  const proxyCopy = action('复制代理地址', 'border', () => copy(proxyUrl), 'copy');
  proxyCopy.hidden = true;
  const proxyHelp = element('p', '', '仅接受本机应用，限一个授权目标。启用后将代理地址填入测试应用，15 分钟自动关闭。HTTPS 仅记录 CONNECT。');
  const proxyPanel = controls('traffic-panel', controls('row', origin, proxyToggle, proxyCopy), proxyHelp);

  const picker = button('选择文件', 'border', () => file.click(), 'folder');
  const importPanel = controls('traffic-panel',
    controls('row', picker, element('span', 'truncate', 'HAR · PCAP · PCAPNG　≤ 1 MiB'), file),
    element('p', '', '每次最多 250 条。抓包文件按 TCP / UDP 会话聚合，可提取首个连续明文 HTTP 请求。'));
  file.onchange = () => perform(async () => {
    const sample = file.files[0];
    file.value = '';
    if (!sample) return;
    if (sample.size > 1048576) throw new Error('请选择不超过 1 MiB 的文件。');
    const format = sample.name.split('.').at(-1).toLowerCase();
    const bytes = new Uint8Array(await sample.arrayBuffer());
    let raw = '';
    for (let pos = 0; pos < bytes.length; pos += 8192) {
      raw += String.fromCharCode(...bytes.subarray(pos, pos + 8192));
    }
    const result = await call('traffic_import', {format, data: btoa(raw)});
    resetFilters();
    await load();
    notify(`已导入 ${result.imported} 条会话`);
  }, picker);

  const port = field('traffic-port', 'Wirefin 本机端口', '端口', 'number');
  port.value = 17890;
  const auth = field('traffic-auth', 'Wirefin 临时令牌', '临时令牌（可选）', 'password');
  const match = field('traffic-match', 'Wirefin 查询词', 'Wirefin 查询词');
  const live = element('input');
  live.type = 'checkbox';
  const liveLabel = element('label', 'row');
  liveLabel.append(live, '每 5 秒同步');
  function stopLive() {
    live.checked = false;
    clearTimeout(livePoll);
    port.disabled = auth.disabled = false;
    auth.value = '';
  }
  async function readWirefin(background = false) {
    clearTimeout(livePoll);
    const args = {port: Number(port.value), query: match.value.trim()};
    if (auth.value) args.token = auth.value;
    if (!live.checked) auth.value = '';
    port.disabled = auth.disabled = live.checked;
    try {
      const result = await call('traffic_wirefin', args);
      if (!dialog.open || wirefinPanel.hidden) return;
      if (!background) {
        resetFilters();
        source.value = 'wirefin';
        notify(`已读取 ${result.updated} 条 Wirefin 会话`);
      }
      await load();
      if (live.checked) livePoll = setTimeout(() => perform(() => readWirefin(true), wirefinSync), 5000);
    } catch (error) {
      stopLive();
      throw error;
    }
  }
  const wirefinSync = action('读取会话', 'border', () => readWirefin(), 'refresh');
  live.onchange = () => {
    if (live.checked) perform(() => readWirefin(), wirefinSync);
    else stopLive();
  };
  const wirefinPanel = controls('traffic-panel',
    controls('row', port, match, auth, wirefinSync),
    controls('row', liveLabel, element('p', '', '本机 HTTP MCP 前 100 条会话。切换面板或关闭窗口会停止同步并清除令牌。')));
  const panels = [proxyPanel, importPanel, wirefinPanel];
  const nav = element('nav', 'nav');
  nav.setAttribute('aria-label', '接入流量');
  function showPanel(index) {
    panels.forEach((panel, pos) => {
      panel.hidden = pos !== index;
      nav.children[pos].setAttribute('aria-pressed', String(pos === index));
    });
    if (index !== 2) stopLive();
  }
  ['本机调试代理', '导入文件', 'Wirefin'].forEach((label, index) => {
    nav.append(button(label, '', () => showPanel(index)));
  });
  showPanel(0);

  const exportHar = action('导出 HAR', 'border', async () => {
    if (!picked.size) throw new Error('请勾选 1–50 条 HTTP 会话');
    const {har} = await call('traffic_export', {ids: [...picked]});
    const url = URL.createObjectURL(new Blob([JSON.stringify(har)], {type: 'application/json'}));
    const link = element('a');
    link.download = 'apitty-flows.har';
    link.href = url;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  });
  const clear = action('清空', 'danger', async () => {
    if (!await confirmAction('清空当前流量？', '仅删除本进程的流量会话，不影响已保存请求。')) return;
    await call('traffic_clear');
    picked.clear();
    selected = null;
    details.replaceChildren(empty);
    await load();
  }, 'trash');
  function resetFilters() {
    status.value = minimum.value = search.value = source.value = '';
    picked.clear();
    selected = null;
    details.replaceChildren(empty);
  }
  function updateCount() {
    exportHar.textContent = picked.size ? `导出 HAR (${picked.size})` : '导出 HAR';
  }
  function rows() {
    const items = document.createDocumentFragment();
    if (!visible.length) {
      const filtered = search.value || source.value || status.value || minimum.value;
      items.append(element('p', 'traffic-blank', filtered ? '没有匹配的会话' : '启动调试代理、导入文件或读取 Wirefin 会话后，在这里查看流量。'));
    }
    for (const flow of visible) {
      const line = element('div', 'row traffic-line' + (selected === flow.id ? ' current' : ''));
      const check = element('input');
      check.setAttribute('aria-label', `导出会话 ${flow.id}`);
      check.type = 'checkbox';
      check.disabled = !flow.method;
      check.checked = picked.has(flow.id);
      check.onchange = () => {
        if (!check.checked) picked.delete(flow.id);
        else if (picked.size < 50) picked.add(flow.id);
        else {
          check.checked = false;
          notify('单次最多导出 50 条');
        }
        updateCount();
      };
      const open = button('', 'traffic-item', () => perform(() => inspect(flow.id)));
      const code = element('span', flow.status >= 400 ? 'fail' : 'pass', flow.status ?? '—');
      const label = controls('row', methodLabel(flow.method || flow.protocol), element('span', 'truncate', flow.target), code);
      const volume = flow.packets ? `${flow.packets} 包` : `${flow.bytes} B`;
      open.title = flow.target;
      open.append(label, element('small', '', `${names[flow.source]} · ${flow.elapsed_ms} ms · ${volume} · #${flow.id}`));
      line.append(check, open);
      items.append(line);
    }
    if (next) items.append(action('加载更多', 'link', () => load(next)));
    list.replaceChildren(items);
    updateCount();
  }

  function timeline(events, packets) {
    const area = element('div', 'traffic-timeline');
    area.append(element('h3', '', `包时间线 · ${events.length} / ${packets}`));
    const max = Math.max(1, ...events.map(event => event.offset_ms));
    let last = 0;
    for (const event of events) {
      const meter = element('meter');
      meter.min = 0;
      meter.max = max;
      meter.value = event.offset_ms;
      meter.title = `距上一帧 ${Math.max(0,event.offset_ms - last).toFixed(1)} ms`;
      meter.setAttribute('aria-label', `相对时间 ${event.offset_ms} 毫秒`);
      last = event.offset_ms;
      area.append(controls('row', element('span', 'truncate', `#${event.frame}`),
        element('strong', ['✕','↻'].includes(event.direction) ? 'fail' : 'pass', event.direction),
        meter, element('span', '', `${event.offset_ms} ms`), element('span', '', `${event.bytes} B`)));
    }
    return area;
  }
  async function inspect(id) {
    selected = id;
    rows();
    details.replaceChildren(element('p', '', '读取中…'));
    const flow = await call('traffic_get', {id});
    if (selected !== id || !dialog.open) return;
    const title = controls('row', element('h3', '', `${flow.protocol} · #${id}`));
    if (flow.request) {
      const convert = action('转为请求', 'primary', async () => {
        const {request} = await call('traffic_to_request', {id});
        dialog.close();
        openTab({request, dirty: true, section: request.body ? 'body' : 'query'});
        notify('已转为草稿，请检查地址、临时变量和请求体。');
      }, 'send');
      title.append(convert);
    }
    const time = flow.timestamp ? new Date(flow.timestamp).toLocaleString() : '时间未知';
    const stamp = flow.remote ? `同步于 ${time}` : time;
    details.replaceChildren(title, element('p', '', `${stamp} · ${flow.elapsed_ms} ms · ${flow.packets} 包${flow.remote ? '' : ` · ${flow.bytes} B`}`));
    if (flow.note) details.append(element('p', 'traffic-note', flow.note));
    if (!flow.request) details.append(element('h3', '', '端点'), element('pre', '', flow.target));
    else {
      const req = flow.request;
      const res = flow.response;
      details.append(element('h3', '', '请求'), element('pre', '', `${req.method} ${req.url}`),
        pretty(JSON.stringify(req.headers)));
      if (req.body) details.append(pretty(req.body));
      details.append(element('h3', '', `响应 · ${flow.status ?? '未识别状态'}`), pretty(JSON.stringify(res.headers)));
      if (res.body) details.append(pretty(res.body));
    }
    if (flow.timeline) details.append(timeline(flow.timeline, flow.packets));
    if (flow.remote) {
      const holder = element('div');
      const token = field('traffic-timeline-token', '时间线临时令牌', `端口 ${flow.remote.port} 临时令牌（可选）`, 'password');
      const read = action('读取时间线', 'border', async () => {
        const args = {id};
        if (token.value) args.token = token.value;
        else if (live.checked && Number(port.value) === flow.remote.port && auth.value) args.token = auth.value;
        token.value = '';
        const result = await call('traffic_timeline', args);
        holder.replaceChildren(timeline(result.events, result.packets));
      }, 'clock');
      holder.append(controls('row', token, read));
      details.append(holder);
    }
    details.scrollTop = 0;
  }

  async function load(before) {
    clearTimeout(poll);
    const id = ++revision;
    const filters = {query: search.value.trim(), before};
    if (source.value) filters.source = source.value;
    if (minimum.value) filters.min_ms = Number(minimum.value);
    if (status.value) filters.status = Number(status.value);
    const data = await call('traffic_list', filters);
    if (id !== revision || !dialog.open) return;
    const {proxy, stats} = data;
    if (proxy?.address !== address) proxyUrl = null;
    address = proxy?.address;
    proxyToggle.textContent = proxy ? '停止代理' : '启动代理';
    proxyCopy.hidden = !proxyUrl;
    if (proxy) origin.value = proxy.origin;
    origin.disabled = !!proxy;
    proxyState.textContent = proxy ? '运行中' : '已关闭';
    proxyState.classList.toggle('pass', !!proxy);
    if (proxy) {
      const expiry = new Date(proxy.expires_ms).toLocaleTimeString();
      proxyHelp.textContent = `${proxy.address} · ${proxy.active} 个连接 · ${expiry} 自动关闭。${proxyUrl ? '复制的地址含临时凭据，仅供授权应用使用。' : '重启代理可生成新凭据。'}`;
    } else proxyHelp.textContent = '仅接受本机应用，限一个授权目标。启用后将代理地址填入测试应用，15 分钟自动关闭。HTTPS 仅记录 CONNECT。';
    summary.textContent = `${stats.matched} / ${stats.stored} 条会话　·　${stats.packets} 包　·　${stats.http_errors} 个 HTTP 错误　·　中位 ${stats.p50_ms} ms　·　P95 ${stats.p95_ms} ms　·　最长 ${stats.slowest_ms} ms`;
    const distribution = element('div', 'traffic-distribution');
    for (const [protocol, count] of Object.entries(stats.protocols)) {
      const filter = button(`${protocol} ${count}`, 'subtle', () => {
        search.value = protocol;
        perform(() => load());
      });
      filter.title = `搜索 ${protocol}`;
      distribution.append(filter);
    }
    if (distribution.childElementCount) summary.append(distribution);
    visible = before ? visible.concat(data.flows) : data.flows;
    next = data.next_before;
    rows();
    if (proxy && visible.length <= 50) poll = setTimeout(() => {
      if (dialog.open && !document.hidden) perform(() => load());
    }, 3000);
  }

  for (const control of [search, source, status, minimum]) {
    control.oninput = () => {
      clearTimeout(debounce);
      debounce = setTimeout(() => perform(() => load()), 250);
    };
  }
  dialog.append(
    controls('row', element('h2', '', '流量工作台'), proxyState, button('关闭流量工作台', 'icon', () => dialog.close(), 'close')),
    controls('dialog-content', nav, ...panels,
      controls('row traffic-filter', search, source, status, minimum, action('刷新会话', 'icon', () => load(), 'refresh')),
      summary, controls('traffic-split', list, details)),
    controls('actions', element('small', '', '仅保留在当前进程，最多 250 条。HAR 可跨进程复用。'), element('div', 'spacer'), clear, exportHar));
  dialog.onclose = () => {
    ++revision;
    clearTimeout(poll);
    clearTimeout(debounce);
    stopLive();
    visible = [];
    list.replaceChildren();
    resetFilters();
  };
  trigger.onclick = () => {
    dialog.showModal();
    perform(() => load());
  };
})();
