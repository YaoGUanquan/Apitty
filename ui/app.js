'use strict';

const $ = id => document.getElementById(id);
const main = document.querySelector('main');
const narrow = matchMedia('(max-width: 820px)');
const token = document.querySelector('meta[name="apitty-token"]').content;
const tabs = [];
let current;
let requests = [], historyRows = [], environments = [], sampleMethods = [];
let showingHistory = false, moreHistory = false, temporary = {};
let noticeTimer;

function element(tag, className = '', text = '') {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = text;
  return node;
}

function icon(name) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  const use = document.createElementNS(ns, 'use');
  use.setAttribute('href', '#' + name);
  svg.setAttribute('aria-hidden', 'true');
  svg.append(use);
  return svg;
}

function button(text, className, action, symbol) {
  const node = element('button', className);
  if (symbol) node.append(icon(symbol));
  if (className.includes('icon')) {
    node.title = text;
    node.setAttribute('aria-label', text);
  } else {
    node.append(text);
  }
  node.onclick = action;
  return node;
}

function methodLabel(method) {
  const node = element('span', 'method', method);
  node.dataset.method = method;
  return node;
}

function notify(message, host) {
  clearTimeout(noticeTimer);
  const notice = $('notice');
  const modal = document.querySelector('dialog[open]:focus-within') || [...document.querySelectorAll('dialog[open]')].at(-1);
  (host?.open ? host : modal || document.body).append(notice);
  notice.textContent = message;
  notice.hidden = false;
  noticeTimer = setTimeout(() => { notice.hidden = true; }, 4200);
}

function confirmAction(question, explanation) {
  const dialog = $('confirm-dialog');
  $('question').textContent = question;
  $('explanation').textContent = explanation;
  dialog.returnValue = '';
  dialog.showModal();
  return new Promise(resolve => {
    dialog.onclose = () => resolve(dialog.returnValue === 'ok');
  });
}

for (const dismiss of document.querySelectorAll('.dismiss')) {
  dismiss.onclick = () => dismiss.closest('dialog').close();
}
$('confirm').onclick = () => $('confirm-dialog').close('ok');

async function call(name, args = {}) {
  let response;
  try {
    response = await fetch('/api/' + name, {
      method: 'POST', headers: {'Content-Type': 'application/json', 'X-Apitty-Token': token},
      body: JSON.stringify(args)
    });
  } catch {
    throw new Error('无法连接本地 Apitty，请检查服务是否运行。');
  }
  if (response.status === 403) throw new Error('本地服务拒绝访问，请重新打开工作台。');
  if (response.status === 413) throw new Error('请求内容超过工作台的大小限制。');
  if (!response.headers.get('content-type')?.includes('application/json')) {
    throw new Error(`本地服务未返回有效数据 (${response.status})`);
  }
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || `操作失败 (${response.status})`);
  markToolAttachments(name, args);
  return data;
}

async function perform(action, control) {
  if (control?.disabled) return;
  if (control) control.disabled = true;
  try {
    await action();
  } catch (error) {
    notify(error.message);
  } finally {
    if (control) control.disabled = false;
  }
}

async function copy(value) {
  await navigator.clipboard.writeText(value);
  notify('已复制');
}

// Keep incomplete input (including invalid JSON) intact when switching tabs.
function createPairs(id, rows, keyTitle, valueTitle, addText, {masked = false, placeholder = ''} = {}) {
  const host = $(id);
  const table = element('div', 'pairs');
  const head = element('div', 'pair');
  head.append(element('span', '', keyTitle), element('span', '', valueTitle));
  table.append(head);
  function add([key, value] = ['', '']) {
    const row = element('div', 'pair');
    const left = element('input');
    const right = element('input');
    left.setAttribute('aria-label', keyTitle);
    right.setAttribute('aria-label', valueTitle);
    left.placeholder = keyTitle;
    right.placeholder = placeholder || valueTitle;
    left.value = key;
    right.type = masked ? 'password' : 'text';
    right.value = value;
    left.spellcheck = right.spellcheck = false;
    left.autocomplete = 'off';
    right.autocomplete = masked ? 'new-password' : 'off';
    row.append(left, right, button(`移除${keyTitle}`, 'icon danger', () => {
      row.remove();
      if (table.children.length === 1) add();
      host.dispatchEvent(new Event('input', {bubbles: true}));
    }, 'close'));
    table.append(row);
    return left;
  }
  if (rows.length) rows.forEach(row => add(row));
  else add();
  host.replaceChildren(table, button(addText, 'subtle', () => add().focus(), 'add'));
}

function readRows(id) {
  return Array.from($(id).querySelectorAll('.pair:not(:first-child)'), row =>
    [row.children[0].value, row.children[1].value]);
}

function toObject(rows, label, parseJson = false) {
  const entries = Object.create(null);
  const seen = new Set();
  for (const [raw, value] of rows) {
    if (!raw && !value) continue;
    const key = raw.trim();
    if (!key && !parseJson) throw new Error(`${label}名称不能为空`);
    const normalized = label === '请求头' ? key.toLowerCase() : key;
    if (seen.has(normalized)) throw new Error(`${label}名称重复`);
    seen.add(normalized);
    try {
      entries[key] = parseJson ? JSON.parse(value) : value;
    } catch {
      throw new Error('期望值必须是有效 JSON，字符串请用双引号包围。');
    }
  }
  return entries;
}

function draftOf(request = {}) {
  const expect = request.expect || {};
  return {
    name: request.name || '', collection: request.collection || '', method: request.method || 'GET',
    url: request.url || '', query: Object.entries(request.query || {}), headers: Object.entries(request.headers || {}),
    disabledHeaders: (request.disabled_default_headers || []).map(key => key.toLowerCase()),
    ...payloadDraft(request), ...docsDraft(request), timeout: request.timeout_ms ?? 15000,
    status: expect.status ?? '', contains: expect.contains ?? '', maxMs: expect.max_ms ?? '',
    assertions: Object.entries(expect.json_equals || {}).map(([key, value]) => [key, JSON.stringify(value)])
  };
}

function capture() {
  current.draft = {
    name: $('name').value, collection: $('collection').value, method: $('method').value,
    url: requestAddress.value(), query: readRows('query'), headers: readRows('header-rows'),
    disabledHeaders: current.draft.disabledHeaders,
    ...readPayload(), ...readDocs(), timeout: $('timeout').value,
    status: $('status').value, contains: $('contains').value, maxMs: $('max-ms').value,
    assertions: readRows('expect-rows')
  };
  return current.draft;
}

function requestOfEditor() {
  const d = capture();
  if (!d.url.trim()) {
    if (!document.querySelector('dialog[open]')) design.mode('edit');
    $('url').focus();
    throw new Error('请填写接口路径或完整 URL');
  }
  for (const id of ['status', 'max-ms', 'timeout']) {
    if (!$(id).validity.valid) {
      expandResult(false);
      editSection(id === 'timeout' ? 'settings' : 'expect');
      $(id).reportValidity();
      throw new Error('请检查数值范围');
    }
  }
  return {
    name: d.name.trim(), collection: d.collection.trim(), method: d.method, url: d.url.trim(),
    query: toObject(d.query, '参数'), ...requestHeaders(d),
    ...payloadRequest(d), ...docsRequest(d), timeout_ms: Number(d.timeout),
    expect: {
      status: d.status ? Number(d.status) : null, contains: d.contains || null,
      max_ms: d.maxMs ? Number(d.maxMs) : null, json_equals: toObject(d.assertions, 'JSON Pointer', true)
    }
  };
}

function editSection(section) {
  current.section = section;
  for (const node of $('edit-nav').children) {
    const active = node.dataset.edit === section;
    node.setAttribute('aria-pressed', String(active));
    $(node.dataset.edit).hidden = !active;
  }
  $('edit-content').scrollTop = 0;
  if (section === 'headers') renderDefaultHeaders();
}

function editorIndicators() {
  const count = id => readRows(id).filter(([a, b]) => a || b).length;
  const assertionCount = count('expect-rows') + ['status', 'max-ms', 'contains'].filter(id => $(id).value).length;
  for (const [id, value] of Object.entries({
    query: count('query'), headers: count('header-rows'), body: payloadIndicators(), expect: assertionCount
  })) {
    document.querySelector(`[data-edit="${id}"] span`).textContent = value || '';
  }
  $('method').dataset.method = $('method').value;
}

function renderEditor() {
  const d = current.draft;
  renderDocs(d);
  $('collection').value = d.collection;
  $('name').value = d.name;
  requestAddress.render(d.url);
  $('method').value = d.method;
  $('timeout').value = d.timeout;
  renderPayload(d);
  $('status').value = d.status;
  $('max-ms').value = d.maxMs;
  $('contains').value = d.contains;
  createPairs('query', d.query, '参数名', '参数值', '添加参数');
  createPairs('header-rows', d.headers, '请求头名称', '请求头值', '添加请求头');
  createPairs('expect-rows', d.assertions, 'JSON Pointer', '期望值 (JSON)', '添加断言', {placeholder: '例如 true、200 或 "ok"'});
  $('delete').hidden = !current.id;
  $('save-request').disabled = !!current.saving;
  editSection(current.section);
  design.render();
  editorIndicators();
}

for (const node of $('edit-nav').children) node.onclick = () => editSection(node.dataset.edit);
$('editor').oninput = event => {
  current.revision++;
  current.dirty = true;
  current.draft.name = $('name').value;
  current.draft.method = $('method').value;
  const tab = $('tabs').querySelector('.current');
  tab.classList.add('dirty');
  if (event.target === $('name')) tab.querySelector('.tab-label').textContent = tabName(current);
  if (event.target === $('method')) tab.querySelector('.method').replaceWith(methodLabel($('method').value));
  if (current.section === 'headers' && (event.target === $('url') || $('header-rows').contains(event.target))) {
    renderDefaultHeaders();
  }
  editorIndicators();
};
$('format').onclick = () => {
  try {
    $('body-input').value = formatJson($('body-input').value);
    $('body-input').dispatchEvent(new Event('input', {bubbles: true}));
  } catch (error) {
    notify(error instanceof RangeError ? error.message : '无法格式化，请检查 JSON 语法');
  }
};

function tabName(tab) {
  if (tab.mode === 'create') return '新建…';
  return tab.draft.name.trim() || '未命名请求';
}

function renderTabs() {
  $('tabs').replaceChildren(...tabs.map(tab => {
    const node = element('div', 'tab');
    node.classList.toggle('current', current === tab);
    node.classList.toggle('dirty', !!tab.dirty);
    const select = button('', '', () => selectTab(tab));
    select.title = tabName(tab);
    select.setAttribute('aria-pressed', String(tab === current));
    select.append(tab.mode === 'create' ? icon('add') : methodLabel(tab.draft.method), element('span', 'tab-label', tabName(tab)));
    node.append(select, button('关闭请求', 'icon', () => closeTab(tab), 'close'));
    return node;
  }));
  $('tabs').querySelector('.current')?.scrollIntoView({block: 'nearest', inline: 'nearest'});
}

function selectTab(tab) {
  if (current) capture();
  current = tab;
  if (narrow.matches) setSidebar(false);
  expandResult(false);
  renderTabs();
  renderEditor();
  renderResult();
  highlightSidebar();
}

function openTab({id, request, run, sampleMethod, dirty = false, section = 'query', mode = id ? 'document' : 'debug'} = {}) {
  if (tabs.length >= 16) return notify('已打开 16 个请求，请先关闭不再使用的标签。');
  if (current && !current.id && !current.run && !current.dirty && !current.busy && !current.uploading && !current.error && (request || run)) {
    tabs.splice(tabs.indexOf(current), 1);
  }
  const tab = {id, run, sampleMethod, dirty, section, mode, draft: draftOf(request), revision: 0, view: 'pretty'};
  tabs.push(tab);
  selectTab(tab);
  if (!request && mode !== 'create') $('url').focus();
}

async function closeTab(tab) {
  if (tab.busy || tab.saving || tab.uploading) return notify('请等待操作完成');
  if (tab.dirty && !await confirmAction('关闭未保存的请求？', '此标签中的更改将丢失。')) return;
  const index = tabs.indexOf(tab);
  if (index < 0) return;
  tabs.splice(index, 1);
  if (!tabs.length) {
    current = undefined;
    openTab();
  } else if (tab === current) selectTab(tabs[index] || tabs.at(-1));
  else renderTabs();
}

async function openSaved(id) {
  const found = tabs.find(tab => tab.id === id);
  if (found) return selectTab(found);
  const saved = await call('get_request', {id});
  const opened = tabs.find(tab => tab.id === id);
  if (opened) return selectTab(opened);
  openTab(saved);
}

async function openRun(id) {
  const found = tabs.find(tab => tab.run?.id === id && !tab.dirty && !tab.revision);
  if (found) return selectTab(found);
  const run = await call('get_run', {id});
  openTab({request: run.request, run});
}

const sampleNames = {GET: '查询参数', POST: '提交 JSON'};
function sample(method) {
  if (!sampleMethods.includes(method)) return;
  const post = method === 'POST';
  openTab({
    sampleMethod: method,
    section: post ? 'body' : 'query',
    request: {
      name: sampleNames[method], collection: '本地示例', method,
      url: location.origin + '/echo', query: post ? {} : {hello: 'Apitty'},
      body: post ? '{\n  "hello": "Apitty"\n}' : null, body_type: 'json',
      expect: {status: 200, json_equals: {[post ? '/body/hello' : '/query/hello']: 'Apitty'}}
    }
  });
}

$('new').onclick = $('new-side').onclick = () => openTab({mode:'create'});
$('try-sample').onclick = () => sample(sampleMethods[0]);
$('duplicate').onclick = () => {
  const draft = capture();
  if (tabs.length >= 16) return notify('请先关闭不再使用的标签。');
  openTab({dirty: true, section: current.section});
  current.draft = {...draft, name: `${draft.name || '未命名请求'} 副本`.slice(0, 100)};
  renderEditor();
  renderTabs();
};
$('save-request').onclick = () => perform(async () => {
  if (organizer.editing) throw new Error('正在整理请求集，请稍后保存');
  const request = requestOfEditor();
  const tab = current;
  const revision = tab.revision;
  tab.saving = true;
  $('save-request').disabled = true;
  try {
    const saved = await call('save_request', {request, id: tab.id});
    tab.id = saved.id;
    tab.sampleMethod = undefined;
    if (revision === tab.revision) {
      tab.dirty = false;
      tab.draft = draftOf(saved.request);
      if (tab === current) renderEditor();
    }
    renderTabs();
    notify(request.url === location.origin + '/echo'
      ? '本地示例已保存。重启后端口可能变化，请检查 /echo 地址。'
      : '已保存到请求集');
    await refresh();
  } finally {
    tab.saving = false;
    if (tab === current) {
      $('save-request').disabled = false;
      $('delete').hidden = !tab.id;
    }
  }
});
$('delete').onclick = () => perform(() => library.remove([current.id], `请求「${tabName(current)}」`, false), $('delete'));

function setSidebar(visible) {
  document.body.classList.toggle('collapsed', !visible);
  $('toggle-side').setAttribute('aria-expanded', String(visible));
}

function selectSidebar(history) {
  library.reset();
  showingHistory = history;
  if (!history) {
    historyRefreshId++;
    historyRows = [];
    moreHistory = false;
  }
  $('history-tab').setAttribute('aria-pressed', String(history));
  $('collection-tab').setAttribute('aria-pressed', String(!history));
  $('new-actions').hidden = history;
  $('resources').hidden = $('resource-height').hidden = history;
  $('search-input').value = '';
  $('search-input').placeholder = history ? '搜索已加载的历史' : '搜索请求';
  $('search-input').setAttribute('aria-label', $('search-input').placeholder);
  if (!history || historyRows.length) renderSidebar();
  perform(history ? refreshHistory : refresh);
}

const closedGroups = new Set();
const sidebarItems = new Map();
let highlighted;
function highlightSidebar() {
  highlighted?.classList.remove('current');
  highlighted = sidebarItems.get(showingHistory ? current.run?.id : current.id);
  highlighted?.classList.add('current');
}

function appendRequests(details, group) {
  for (const row of group) {
    const item = button('', 'item', () => perform(() => openSaved(row.id)));
    item.append(methodLabel(row.method), element('span', 'item-label', row.name));
    sidebarItems.set(row.id, item);
    item.title = row.url;
    details.append(library.wrap(item, [row.id], `请求「${row.name}」`, false, row));
  }
}

function renderSidebar() {
  const list = $('sidebar-list');
  sidebarItems.clear();
  const search = $('search-input').value.trim().toLowerCase();
  const matches = item => [item.name, item.method, item.url, item.collection || ''].some(s => s.toLowerCase().includes(search));
  const source = showingHistory ? historyRows : requests;
  const rows = search ? source.filter(matches) : source;
  const content = document.createDocumentFragment();
  const examples = search || showingHistory ? [] : sampleMethods;
  library.begin(rows, examples, search);
  if (showingHistory) {
    for (const row of rows) {
      const item = button('', 'item history-item', () => perform(() => openRun(row.id)));
      sidebarItems.set(row.id, item);
      const top = element('div', 'row');
      top.append(methodLabel(row.method), element('span', 'item-label', row.name || row.url),
        element('span', 'history-status ' + (row.passed ? 'pass' : 'fail'), row.status ?? '失败'));
      const detail = `${new Date(row.timestamp).toLocaleString()} · ${row.elapsed_ms} ms`;
      item.append(top, element('small', 'truncate', detail));
      item.title = `${row.url} · ${detail}`;
      content.append(library.wrap(item, [row.id], `历史记录 #${row.id}「${row.name || row.method}」`));
    }
    if (!rows.length) content.append(element('p', '', historyMessage || (search ? '没有匹配的记录' : '发送请求后，记录会显示在这里。')));
    if (moreHistory) {
      const more = button('加载更早记录', 'link', () => perform(async () => {
        const before = historyRows.at(-1).id;
        const data = await call('list_history', {before, limit: 50});
        if (historyRows !== source || historyRows.at(-1)?.id !== before) return;
        historyRows.push(...data.history);
        moreHistory = data.history.length === 50;
        renderSidebar();
      }, more));
      content.append(more);
    }
    $('clear-history').disabled = !historyRows.length;
  } else {
    const groups = new Map(search ? [] : organizer.folders.map(name => [name, []]));
    for (const row of rows) {
      if (!groups.has(row.collection)) groups.set(row.collection, []);
      groups.get(row.collection).push(row);
    }
    for (const [name, group] of groups) {
      const details = element('details');
      const heading = element('summary');
      heading.append(icon('down'), icon('folder'), element('span', 'truncate', name), element('small', '', group.length));
      details.append(heading);
      details.open = !!search || !closedGroups.has(name);
      if (details.open) appendRequests(details, group);
      details.ontoggle = () => {
        if (search || !details.isConnected) return;
        if (!details.open) return closedGroups.add(name);
        closedGroups.delete(name);
        // Group actions always have all IDs, even before first expansion.
        if (details.childElementCount === 1) {
          appendRequests(details, group);
          highlightSidebar();
          library.updateChecks();
        }
      };
      const label = search ? `分组「${name}」中的匹配请求` : `分组「${name}」`;
      content.append(library.wrap(details, group.map(row => row.id), label, true, {collection:name}));
    }
    if (!rows.length && search) content.append(element('p', '', '没有匹配的请求'));
    if (!groups.size && !search) {
      const start = element('div', 'start');
      start.append(icon('folder'), element('strong', '', '暂无已保存的接口'), element('p', '', '右键新建接口或文件夹，拖动调整顺序。'));
      content.append(start);
    }
    if (examples.length) {
      const samples = element('div', 'sample-group');
      samples.append(library.wrap(element('div', 'section-label', '本地示例'), examples, '全部内置示例', true));
      for (const method of examples) {
        const name = sampleNames[method];
        const item = button('', 'item', () => sample(method));
        item.append(methodLabel(method), element('span', 'item-label', name));
        samples.append(library.wrap(item, [method], `内置示例「${name}」`));
      }
      content.append(samples);
    }
  }
  list.replaceChildren(content);
  highlightSidebar();
  library.updateChecks();
}

let refreshId = 0, environmentLoaded = false;
let historyRefreshId = 0;
let historyMessage = '';

// Follow each list's cursor sequentially. Superseded refreshes must not fetch more pages.
async function loadPages(id, list, cursorKey) {
  const rows = [];
  let cursor;
  while (id === refreshId) {
    const page = await call(`list_${list}`, cursor == null ? {} : {[cursorKey]: cursor});
    if (id !== refreshId) return;
    rows.push(...page[list]);
    const next = page[`next_${cursorKey}`];
    if (next == null) return rows;
    if (next === cursor || !page[list].length) throw new Error('数据分页异常，请重新同步。');
    cursor = next;
  }
}

// Sending a request changes history only. Keep its refresh independent of
// the request/environment cursors so it can't cancel a pending workspace sync.
async function refreshHistory() {
  if (!showingHistory) return;
  const id = ++historyRefreshId;
  const rows = [];
  let more;
  if (!historyRows.length) {
    historyMessage = '正在加载历史记录…';
    renderSidebar();
  }
  try {
    do {
      const limit = historyRows.length - rows.length > 50 ? 100 : 50;
      const page = await call('list_history', {before: rows.at(-1)?.id, limit});
      if (id !== historyRefreshId) return;
      rows.push(...page.history);
      more = page.history.length === limit;
    } while (more && rows.length < historyRows.length);
  } catch (error) {
    if (id !== historyRefreshId) return;
    if (!historyRows.length) {
      historyMessage = '历史记录加载失败，请重试。';
      renderSidebar();
    }
    throw error;
  }
  historyMessage = '';
  historyRows = rows;
  moreHistory = more;
  renderSidebar();
}

async function refresh() {
  const id = ++refreshId;
  const historyId = historyRefreshId;
  try {
    const [saved, env, {samples}, order] = await Promise.all([
      loadPages(id, 'requests', 'before'), loadPages(id, 'environments', 'after'), call('list_samples'), call('environment_order')
    ]);
    if (id !== refreshId) return;
    const layout = await call('library_layout');
    if (id !== refreshId) return;
    if (historyId === historyRefreshId) await refreshHistory();
    if (id !== refreshId) return;
    sampleMethods = samples;
    $('sample-hint').hidden = !samples.length;
    requests = organizer.arrange(saved, layout);
    const rank = new Map(order.map((name, index) => [name, index]));
    environments = env.sort((a, b) => (rank.get(a.name) ?? order.length) - (rank.get(b.name) ?? order.length));
    renderEnvironmentOptions(environmentLoaded ? $('environment').value : '本地环境');
    environmentLoaded = true;
    const collections = new Set(organizer.folders);
    $('collection-names').replaceChildren(...Array.from(collections, name => new Option(name, name)));
    $('data-count').textContent = `${collections.size} 个分组 · ${requests.length} 个请求`;
    $('local-status').className = '';
    $('local-status').textContent = '本地服务已连接';
    if (!showingHistory) renderSidebar();
  } catch (error) {
    if (id !== refreshId) return;
    $('local-status').className = 'fail';
    $('local-status').textContent = '同步失败';
    throw error;
  }
}

function setupSplitter(id, panel, horizontal) {
  const handle = $(id);
  const size = () => horizontal ? panel.offsetHeight : panel.offsetWidth;
  const position = event => horizontal ? -event.clientY : event.clientX;
  const minimum = horizontal ? 48 : 228;
  const maximum = () => horizontal ? Math.max(minimum, $('sidebar').clientHeight - 290)
    : Math.min(600, Math.floor(innerWidth * (innerWidth <= 820 ? .88 : .45)));
  function sync() {
    handle.setAttribute('aria-valuemin', minimum);
    handle.setAttribute('aria-valuemax', maximum());
    handle.setAttribute('aria-valuenow', size());
  }
  function resize(value) {
    panel.style.setProperty('--' + id, `${Math.max(minimum, Math.min(maximum(), value))}px`);
    if (horizontal) panel.style.setProperty('--resource-limit', '100%');
  }
  new ResizeObserver(sync).observe(panel);
  let offset;
  handle.onpointerdown = event => {
    if (event.button !== 0 || !event.isPrimary) return;
    offset = size() - position(event);
    handle.setPointerCapture(event.pointerId);
  };
  handle.onpointermove = event => {
    if (handle.hasPointerCapture(event.pointerId)) resize(offset + position(event));
  };
  handle.onkeydown = event => {
    const keys = horizontal ? ['ArrowDown', 'ArrowUp'] : ['ArrowLeft', 'ArrowRight'];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    resize(size() + (event.key === keys[0] ? -16 : 16));
  };
}
setupSplitter('sidebar-width', $('sidebar'), false);
setupSplitter('resource-height', $('resources'), true);

$('search-input').oninput = renderSidebar;
$('toggle-side').onclick = () => setSidebar(document.body.classList.contains('collapsed'));
$('scrim').onclick = () => setSidebar(false);
$('collection-tab').onclick = () => selectSidebar(false);
$('history-tab').onclick = () => selectSidebar(true);
$('refresh-list').onclick = () => perform(async () => {
  await refresh();
  await design.reload();
  const savedIds = new Set(requests.map(row => row.id));
  let detached = false;
  for (const open of tabs) {
    if (open.id && !savedIds.has(open.id) && !open.saving) {
      open.id = undefined;
      open.dirty = true;
      detached = true;
    }
  }
  if (detached) {
    $('delete').hidden = !current.id;
    renderTabs();
    notify('已删除的请求已转为草稿，当前内容仍可另存。');
  }
  const tab = current;
  if (!tab.id || tab.dirty || tab.saving || tab.busy || tab.uploading) return;
  const saved = await call('get_request', {id: tab.id});
  if (tab !== current || tab.id !== saved.id || tab.dirty || tab.saving || tab.busy || tab.uploading) return;
  tab.draft = draftOf(saved.request);
  renderTabs();
  renderEditor();
}, $('refresh-list'));
$('clear-history').onclick = () => perform(async () => {
  if (!await confirmAction('清空全部历史记录？', '包含尚未加载的历史记录。此操作无法撤销。')) return;
  await call('clear_history');
  library.apply({}, true);
  await refresh();
});

function expandResult(expand) {
  main.classList.toggle('expanded', expand);
  $('expand-result').replaceChildren(icon(expand ? 'shrink' : 'expand'));
  $('expand-result').setAttribute('aria-pressed', String(expand));
}

// Change whitespace only: a JSON.parse/stringify round trip would round long IDs.
function formatJson(text) {
  if (text.length > 256 * 1024) throw new RangeError('内容过大，已保留原文');
  JSON.parse(text);
  const tokens = /"(?:\\.|[^"\\])*"|[^\s"[\]{},:]+|[\[\]{},:]/g;
  let depth = 0, previous = '', formatted = '';
  for (const [token] of text.matchAll(tokens)) {
    const closing = token === '}' || token === ']';
    const afterOpen = previous === '{' || previous === '[';
    if (closing) depth--;
    if (depth > 128 || formatted.length > 1024 * 1024) throw new RangeError('内容过大，已保留原文');
    if ((closing && !afterOpen) || (afterOpen && !closing) || previous === ',') {
      formatted += '\n' + '  '.repeat(depth);
    }
    formatted += token === ':' ? ': ' : token;
    if (token === '{' || token === '[') depth++;
    previous = token;
  }
  return formatted;
}

// Avoid creating a DOM node per token for large responses.
function pretty(text) {
  try {
    text = formatJson(text);
  } catch {
    return element('pre', '', text);
  }
  if (text.length > 32000) return element('pre', '', text);
  const pre = element('pre');
  const tokens = /"(?:\\.|[^"\\])*":?|true|false|null|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g;
  let start = 0;
  for (const match of text.matchAll(tokens)) {
    const token = match[0];
    const type = token.endsWith(':') ? 'key' : token.startsWith('"') ? 'string' : /^[-0-9]/.test(token) ? 'number' : 'literal';
    pre.append(text.slice(start, match.index), element('span', type, token));
    start = match.index + token.length;
  }
  pre.append(text.slice(start));
  return pre;
}

function renderResult() {
  const {run, view, busy, error} = current;
  const output = $('result');
  const summary = $('summary');
  output.replaceChildren();
  output.scrollTop = 0;
  summary.replaceChildren();
  summary.classList.toggle('busy', !!busy);
  $('send-request').disabled = !!busy;
  $('send-request').querySelector('span').textContent = busy ? '发送中' : '发送';
  $('result-nav').hidden = $('copy-result').hidden = !run;
  $('empty-result').hidden = !!(run || busy || error);
  output.hidden = !$('empty-result').hidden;
  $('run-note').textContent = run ? `#${run.id} · ${run.environment || '无环境'} · ${new Date(run.timestamp).toLocaleString()}` : '';
  if (busy) summary.textContent = '正在等待响应…';
  if (error) output.append(element('p', 'message fail', error));
  if (!run) return;
  const r = run.response;
  const size = r.bytes >= 1024 ? `${(r.bytes / 1024).toFixed(1)} KiB` : `${r.bytes} B`;
  summary.append(element('span', 'badge' + (r.passed ? '' : ' fail'), `${r.status ?? ''} ${r.passed ? '通过' : '失败'}`),
    element('span', '', `${r.elapsed_ms} ms`), element('span', '', size));
  for (const item of $('result-nav').children) {
    item.setAttribute('aria-pressed', String(item.dataset.view === view));
  }
  if (r.error) output.append(element('p', 'message fail', r.error));
  if (r.truncated) output.append(element('p', 'message fail', '响应过大，仅保留了部分内容。'));
  if (view === 'checks') {
    for (const check of r.checks) {
      const row = element('div', 'row check-row ' + (check.passed ? 'pass' : 'fail'));
      row.append(icon(check.passed ? 'check' : 'close'), check.passed ? '通过' : '失败', element('span', '', check.label));
      output.append(row);
    }
    if (!r.checks.length) output.append(element('p', '', '没有断言结果'));
  } else if (view === 'request') {
    output.append(element('p', 'message', run.sent
      ? '实际发送的请求，敏感信息已隐藏。上方编辑器保留变量模板。'
      : '这条历史记录只保留了请求模板。'));
    output.append(pretty(JSON.stringify(run.sent ?? run.request)));
  } else if (view === 'headers') {
    output.append(pretty(JSON.stringify(r.headers)));
  } else if (r.body) {
    output.append(view === 'pretty' ? pretty(r.body) : element('pre', '', r.body));
  } else if (!r.error) {
    output.append(element('p', '', '响应体为空'));
  }
}

function runContext() {
  return {environment: $('environment').value || undefined, variables: temporary};
}

$('send-request').onclick = () => perform(async () => {
  const tab = current;
  if (tab.busy || tab.mode === 'create') return;
  if (tab.mode !== 'debug') design.mode('debug');
  const request = requestOfEditor();
  tab.busy = true;
  tab.run = tab.error = null;
  tab.view = 'pretty';
  renderResult();
  try {
    tab.run = await call('send_request', {request, ...runContext()});
    if (current !== tab) notify(`${tabName(tab)}：${tab.run.response.passed ? '通过' : '失败'}`);
  } catch (error) {
    tab.error = error.message;
    notify(error.message);
  } finally {
    tab.busy = false;
    if (tab === current) renderResult();
  }
  await refreshHistory();
});
for (const item of $('result-nav').children) {
  item.onclick = () => {
    current.view = item.dataset.view;
    renderResult();
  };
}
$('copy-result').onclick = () => perform(() => {
  const {run, view} = current;
  const text = $('result').querySelector('pre')?.textContent;
  return copy(text ?? (view === 'checks' ? JSON.stringify(run.response.checks, null, 2) : run.response.body));
});
$('expand-result').onclick = () => expandResult(!main.classList.contains('expanded'));

function setTemporary(vars) {
  temporary = vars;
  requestAddress.refresh();
  const count = Object.keys(vars).length;
  $('open-env').classList.toggle('active', count > 0);
  $('open-env').title = count ? `已应用 ${count} 个临时变量` : '环境与临时变量';
}

function renderEnvironmentOptions(selected) {
  const picker = $('environment');
  picker.replaceChildren(...environments.map(e => new Option(e.name, e.name)));
  if (environments.some(e => e.name === selected)) picker.value = selected;
  else setTemporary({});
  requestAddress.refresh();
}

let movingEnvironment = false;
function renderEnvironmentList() {
  $('env-list').replaceChildren(...environments.map(({name}, index) => {
    const selected = name === $('edit-env').value;
    const row = element('div', selected ? 'row active' : 'row');
    const pick = button('', 'env-select-row', () => {
      if (selected) return;
      $('edit-env').value = name;
      showEnvironment();
      $('env-name').focus();
    });
    pick.title = name;
    pick.setAttribute('aria-pressed', String(selected));
    pick.append(element('span', 'truncate', name));
    if (name === $('environment').value) pick.append(element('small', '', '使用中'));
    row.append(pick);
    for (const delta of [-1, 1]) {
      const target = index + delta;
      const move = button((delta < 0 ? '上移' : '下移') + name, 'icon', () => perform(async () => {
        if (movingEnvironment) return;
        movingEnvironment = true;
        try {
          const next = environments.slice();
          [next[index], next[target]] = [next[target], next[index]];
          await call('save_environment_order', {order: next.map(e => e.name)});
          environments = next;
          renderEnvironmentOptions($('environment').value);
          renderEnvironmentList();
          $('env-list').children[target].firstChild.focus();
        } finally { movingEnvironment = false; }
      }));
      move.textContent = delta < 0 ? '↑' : '↓';
      move.disabled = !environments[target];
      row.append(move);
    }
    return row;
  }));
}

function showEnvironment() {
  const env = environments.find(item => item.name === $('edit-env').value);
  $('env-name').value = env?.name || '';
  renderEnvironmentList();
  $('delete-env').disabled = environments.length <= 1;
  $('delete-env').title = environments.length <= 1 ? '至少保留一个环境' : '';
  $('delete-env').hidden = !env;
  const {base_url = '', ...others} = env?.variables || {};
  $('env-base-url').value = base_url;
  $('env-base-override').hidden = !Object.hasOwn(temporary, 'base_url') || $('edit-env').value !== $('environment').value;
  createPairs('env-rows', Object.entries(others), '变量名', '变量值', '添加环境变量');
}

$('environment').onchange = () => setTemporary({});
$('env-new').onclick = () => {
  $('edit-env').value = '';
  showEnvironment();
  $('env-name').focus();
};
$('env-local').onclick = () => {
  $('env-base-url').value = 'http://127.0.0.1:8080';
  $('env-base-url').focus();
};
$('open-env').onclick = () => {
  $('edit-env').value = $('environment').value;
  showEnvironment();
  $('temporary-section').open = Object.keys(temporary).length > 0;
  createPairs('temp-rows', Object.entries(temporary), '变量名', '临时值', '添加临时变量', {masked: true});
  $('env-dialog').showModal();
};
$('env-dialog').onclose = () => $('temp-rows').replaceChildren();
$('save-env').onclick = () => perform(async () => {
  const name = $('env-name').value.trim();
  if (!name) throw new Error('请填写环境名称');
  const original = $('edit-env').value;
  if (original !== name && environments.some(env => env.name === name)) throw new Error('此环境已存在，请选择后编辑。');
  const variables = toObject(readRows('env-rows'), '变量');
  requestAddress.applyBase(variables);
  const order = environments.map(e => e.name === original ? name : e.name);
  if (!original) order.push(name);
  await call('edit_environment', {original, environment: {name, variables}, order});
  await refresh();
  if ($('environment').value !== name) setTemporary({});
  $('environment').value = name;
  requestAddress.refresh();
  $('env-dialog').close();
  notify('已保存并使用环境');
}, $('save-env'));
$('delete-env').onclick = () => perform(async () => {
  const name = $('edit-env').value;
  if (!await confirmAction('删除环境？', `「${name}」中的变量将一并删除。`)) return;
  await call('delete_environment', {name});
  await refresh();
  $('env-dialog').close();
}, $('delete-env'));
$('reset-vars').onclick = () => {
  setTemporary({});
  $('env-dialog').close();
  notify('已清除临时变量');
};
$('apply-vars').onclick = () => perform(() => {
  const vars = toObject(readRows('temp-rows'), '变量');
  if (Object.keys(vars).some(key => !/^[a-zA-Z0-9_]{1,100}$/.test(key))) throw new Error('变量名只支持英文字母、数字或下划线（1–100 个字符）');
  setTemporary(vars);
  $('env-dialog').close();
  notify(`已应用 ${Object.keys(vars).length} 个临时变量`);
});

function batchChoices() {
  return [...$('batch-list').querySelectorAll('input')];
}

function batchSelection() {
  const choices = batchChoices();
  const count = choices.filter(choice => choice.checked).length;
  $('select-all').checked = count > 0 && count === choices.length;
  $('select-all').indeterminate = count > 0 && count < choices.length;
  $('batch-note').textContent = `已选 ${count} 项，最多 50 项`;
  $('run-batch').disabled = !count || count > 50;
}

$('select-all').onchange = () => {
  for (const item of batchChoices()) item.checked = $('select-all').checked;
  batchSelection();
};
$('batch-list').onchange = batchSelection;
let preparingBatch = false;
async function prepareBatch() {
  if (preparingBatch) return;
  preparingBatch = true;
  $('batch-list').replaceChildren();
  $('select-all').disabled = true;
  batchSelection();
  $('batch-desc').textContent = '正在读取已保存的请求…';
  try {
    await refresh();
  } catch (error) {
    $('batch-desc').textContent = '请求列表加载失败，请刷新重试。';
    throw error;
  } finally {
    preparingBatch = false;
  }
  $('batch-desc').textContent = `当前环境：${$('environment').value || '无环境'}。按列表顺序发送已保存的版本，包含已应用的临时变量。`;
  const list = $('batch-list');
  list.replaceChildren();
  if (!requests.length) list.append(element('p', '', '保存请求后，就可以在这里选择和运行。'));
  for (const row of requests) {
    const item = element('div', 'row batch-item');
    const label = element('label');
    label.title = row.url;
    const input = element('input');
    input.type = 'checkbox';
    input.value = row.id;
    label.append(input, methodLabel(row.method), element('span', 'truncate', `${row.collection} / ${row.name}`));
    item.append(label, element('div', 'batch-result'));
    list.append(item);
  }
  $('select-all').disabled = !requests.length;
  batchSelection();
}
$('open-batch').onclick = () => automation.open('batch');

$('run-batch').onclick = () => perform(async () => {
  const choices = batchChoices();
  const ids = choices.filter(item => item.checked).map(item => Number(item.value));
  const controls = [...choices, $('select-all'), $('stop-early'), $('open-batch'), $('run-batch')];
  for (const control of controls) control.disabled = true;
  $('run-batch').classList.add('busy');
  for (const out of $('batch-list').querySelectorAll('.batch-result')) out.replaceChildren();
  $('batch-note').textContent = `测试中，共 ${ids.length} 项…`;
  try {
    const data = await call('run_batch', {ids, ...runContext(), stop_on_failure: $('stop-early').checked});
    const note = `${data.passed} 通过 · ${data.failed} 失败 · ${data.skipped} 未执行`;
    $('batch-note').textContent = note;
    if (!$('test-dialog').open || $('test-batch').hidden) notify(note);
    const results = new Map(data.results.map(row => [row.request_id, row]));
    for (const input of choices) {
      if (!input.checked) continue;
      const result = results.get(Number(input.value));
      const out = input.closest('.batch-item').querySelector('.batch-result');
      if (result) {
        const open = button(`${result.passed ? '通过' : '失败'} ${result.status || '—'} · ${result.elapsed_ms} ms`,
          result.passed ? 'pass' : 'fail', () => perform(async () => {
            await openRun(result.id);
            $('test-dialog').close();
          }));
        open.title = '打开测试详情';
        out.append(open);
      } else out.append(element('small', '', '未执行'));
    }
  } catch (error) {
    $('batch-note').textContent = '执行异常，请查看历史记录';
    notify(error.message);
  } finally {
    $('run-batch').classList.remove('busy');
    for (const control of controls) control.disabled = false;
    await refreshHistory();
  }
});

function useTheme(dark) {
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  $('theme').replaceChildren(icon(dark ? 'sun' : 'moon'), dark ? '切换到浅色主题' : '切换到深色主题');
}
$('theme').onclick = () => {
  useTheme(document.documentElement.dataset.theme !== 'dark');
  localStorage.setItem('apitty-theme', document.documentElement.dataset.theme);
};
const theme = localStorage.getItem('apitty-theme');
useTheme(theme ? theme === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches);
narrow.onchange = () => setSidebar(!narrow.matches);
setSidebar(!narrow.matches);
document.onkeydown = event => {
  if (event.isComposing || document.querySelector('dialog[open]') || event.target.closest?.('#assistant')) return;
  if (event.key === 'Escape') {
    expandResult(false);
    if (narrow.matches) setSidebar(false);
  }
  if (!event.ctrlKey && !event.metaKey) return;
  const action = {enter: 'send-request', s: 'save-request'}[event.key.toLowerCase()];
  if (action) {
    event.preventDefault();
    if (current.mode === 'create' || (action === 'send-request' && current.mode === 'mock')) return;
    $(action).click();
  }
};
function pendingWork() {
  return tabs.some(tab => tab.dirty || tab.busy || tab.saving || tab.uploading) || $('run-batch').classList.contains('busy');
}
window.onbeforeunload = event => {
  if (pendingWork()) {
    event.preventDefault();
    event.returnValue = true;
  }
};
$('open-settings').onclick = () => $('settings-dialog').showModal();
$('settings-env').onclick = () => $('open-env').click();
$('settings-storage').onclick = () => $('open-storage').click();
$('settings-update').onclick = () => $('open-update').click();
$('open-mcp').onclick = () => perform(async () => {
  const {command, args} = await call('info');
  const path = command.replace(/['‘’‚‛]/g, '$&$&');
  $('cli-command').textContent = `codex mcp add apitty -- '${path}' mcp`;
  $('config').textContent = JSON.stringify({mcpServers: {apitty: {command, args}}}, null, 2);
  $('mcp-dialog').showModal();
}, $('open-mcp'));
$('copy-cli').onclick = () => perform(() => copy($('cli-command').textContent));
$('copy-mcp').onclick = () => perform(() => copy($('config').textContent));

document.addEventListener('DOMContentLoaded', () => {
  openTab({mode:'create'});
  renderSidebar();
  perform(refresh).then(design.reload);
}, {once: true});
