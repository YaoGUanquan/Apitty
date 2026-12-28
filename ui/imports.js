// Shared with the tab editor. These declarations are hoisted before openTab().
function docsDraft(request = {}) {
  return {
    description: request.description || '',
    parameterDocs: Object.entries(request.parameter_docs || {}),
    responseExample: request.response_example || ''
  };
}

function readDocs() {
  return {
    description: $('docs-description').value,
    parameterDocs: readRows('docs-params'),
    responseExample: $('docs-example').value
  };
}

function docsRequest(draft) {
  return {
    description: draft.description,
    parameter_docs: toObject(draft.parameterDocs, '参数说明'),
    response_example: draft.responseExample
  };
}

function docsDialog(id, title) {
  const dialog = element('dialog', 'docs-dialog');
  dialog.id = id;
  dialog.setAttribute('aria-label', title);
  const header = element('div', 'row');
  const close = button('关闭', 'icon', () => dialog.close(), 'close');
  header.append(element('h2', '', title), close);
  const content = element('div', 'dialog-content');
  const actions = element('div', 'actions');
  dialog.append(header, content, actions);
  document.body.append(dialog);
  dialog.addEventListener('close', () => {
    if (dialog.contains($('notice'))) document.body.append($('notice'));
    dialog.remove();
  });
  return {dialog, content, actions, close};
}

function docInput(host, tag, id, title, placeholder) {
  const label = element('label', '', title);
  const control = element(tag);
  control.id = id;
  control.placeholder = placeholder;
  control.spellcheck = false;
  control.autocomplete = 'off';
  label.append(control);
  host.append(label);
  return control;
}

function renderDocs(draft) {
  if (!$('docs-description')) {
    const host = $('docs');
    const tools = element('div', 'row docs-actions');
    const preview = button('预览与导出', 'border', () => perform(() => previewDocs(false), preview));
    const group = button('导出分组', 'border', () => perform(() => previewDocs(true), group));
    tools.append(element('h3', '', '接口文档'), group, preview,
      button('导出数据', 'border', exchangeDialog));
    host.append(tools);
    docInput(host, 'textarea', 'docs-description', '接口说明', '用途、使用条件、业务规则…');
    const params = element('div');
    params.id = 'docs-params';
    host.append(element('h3', '', '参数说明'), params);
    docInput(host, 'textarea', 'docs-example', '响应示例', '{"ok": true, "data": []}');
    host.append(element('p', '', '说明和示例会随请求一起保存，不参与发送。请勿填写真实凭据。'));
  }
  $('docs-description').value = draft.description;
  $('docs-example').value = draft.responseExample;
  createPairs('docs-params', draft.parameterDocs, '参数名', '参数说明', '添加说明', {placeholder: '用途、类型或示例'});
  const data = element('datalist');
  data.id = 'docs-suggestions';
  $('docs-params').append(data);
  $('docs-params').onfocusin = event => {
    if (!event.target.matches('.pair input:first-child')) return;
    data.replaceChildren();
    for (const [prefix, id] of [['query', 'query'], ['header', 'header-rows'], ['field', 'multipart-fields']]) {
      for (const [key] of readRows(id)) {
        if (key) data.append(new Option(`${prefix}.${key}`));
      }
    }
    event.target.setAttribute('list', data.id);
  };
}

async function previewDocs(group) {
  const collection = $('collection').value.trim() || '默认分组';
  const args = group ? {collection} : {request: requestOfEditor()};
  const filename = group ? collection : args.request.name || '接口文档';
  const {markdown, count} = await call('export_markdown', args);
  const {dialog, content, actions} = docsDialog('docs-preview', group ? `分组文档 · ${count} 个已保存接口` : 'Markdown 预览');
  content.append(element('pre', 'docs-markdown', markdown));
  actions.append(button('复制 Markdown', 'border', () => perform(() => copy(markdown)), 'copy'),
    button('保存 .md', 'primary', () => perform(() => window.saveOutput({
      category: 'docs', stem: filename, ext: 'md', content: markdown
    }))));
  dialog.showModal();
}

function transferSection(host, title, hint = '') {
  const section = element('section', 'transfer-section');
  section.append(element('h3', '', title));
  if (hint) section.append(element('p', '', hint));
  host.append(section);
  return section;
}

function formatCards(host, formats, onChange) {
  const grid = element('div', 'format-grid');
  const cards = new Map();
  let value;
  function choose(key) {
    if (value === key) return;
    value = key;
    for (const [id, node] of cards) node.setAttribute('aria-pressed', String(id === key));
    onChange(key);
  }
  for (const [id, name, hint, symbol] of formats) {
    const card = button('', 'format-card', () => choose(id));
    const mark = element('span', `format-mark format-${id}`);
    mark.append(symbol === 'md' ? 'M↓' : icon(symbol));
    const description = element('span', 'format-label');
    description.append(element('strong', '', name), element('small', '', hint));
    card.append(mark, description, icon('check'));
    cards.set(id, card);
    grid.append(card);
  }
  host.append(grid);
  return {choose, get value() { return value; }, disable: flag => {
    for (const card of cards.values()) card.disabled = flag;
  }};
}

function exchangeDialog() {
  const {dialog, content, actions} = docsDialog('exchange-dialog', '导出数据');
  const formats = transferSection(content, '选择数据格式');
  const target = formatCards(formats, [
    ['apifox', 'Apifox', 'Postman 兼容格式', 'send'],
    ['postman', 'Postman', 'Collection 2.1', 'flow'],
    ['markdown', 'Markdown', '接口文档', 'md']
  ], configure);
  const range = transferSection(content, '导出范围');
  const fields = element('div', 'row fields transfer-panel');
  const scope = docInput(fields, 'select', 'exchange-scope', '导出范围', '');
  const group = docInput(fields, 'select', 'exchange-group', '文件夹', '');
  const counts = new Map();
  for (const {collection} of requests) counts.set(collection, (counts.get(collection) || 0) + 1);
  for (const [name, count] of counts) group.add(new Option(`${name} · ${count} 个接口`, name));
  const active = $('collection').value.trim() || '默认分组';
  if (counts.has(active)) group.value = active;
  if (!counts.size) group.add(new Option('暂无已保存的接口', ''));
  range.append(fields);
  const options = transferSection(content, '格式与环境');
  const panel = element('div', 'transfer-panel');
  const guide = element('p'), format = element('strong');
  const env = element('div', 'row transfer-env');
  env.append(icon('globe'), element('span', 'truncate', `当前环境：${$('environment').value || '无环境'}`),
    element('span', '', '保留变量占位符，不导出环境值或临时变量'));
  panel.append(format, guide, env);
  options.append(panel);
  const result = element('div', 'import-result');
  const status = element('span','spacer');
  status.setAttribute('role', 'status');
  content.append(result);
  let snapshot, revision = 0;
  function configure(key) {
    const md = key === 'markdown', previous = scope.value;
    scope.replaceChildren();
    if (md) scope.add(new Option('当前编辑内容', 'draft'));
    if (current.id) scope.add(new Option('当前接口（已保存版本）', 'request'));
    scope.add(new Option('整个文件夹', 'group'));
    if (previous && (!md || counts.size) && previous !== 'draft') scope.value = previous;
    format.textContent = md ? 'Markdown · .md' : 'Postman Collection 2.1 · JSON';
    guide.textContent = md ? '包含接口说明、参数和响应示例。整组导出只读取已保存的版本。'
      : key === 'apifox' ? '在 Apifox 选择「导入数据 → Postman」，导入这个 JSON 文件。'
      : '在 Postman 选择 Import，导入这个 JSON 文件。';
    reset();
  }
  function reset() {
    revision++;
    group.parentElement.hidden = scope.value !== 'group';
    snapshot = null;
    save.disabled = true;
    copyDoc.hidden = true;
    result.replaceChildren();
    const count = scope.value === 'group' ? counts.get(group.value) || 0 : 1;
    preview.disabled = !count || count > 50;
    status.textContent = !count ? '请先保存接口，或选择 Markdown 导出编辑内容。'
      : count > 50 ? '单次最多 50 个接口，请拆分文件夹。'
      : scope.value !== 'draft' && current.dirty ? '仅导出已保存的版本，不含未保存的修改。'
      : `已选 ${count} 个接口`;
  }
  const preview = button('预览', 'border', () => perform(async () => {
    reset();
    const id = revision, md = target.value === 'markdown';
    const args = scope.value === 'group' ? {collection:group.value}
      : scope.value === 'draft' ? {request:requestOfEditor()} : md ? {id:current.id} : {request_id:current.id};
    if (!md) Object.assign(args, {format:target.value, raw:true});
    status.textContent = '正在生成预览…';
    preview.disabled = true;
    try {
      const data = await call(md ? 'export_markdown' : 'export_collection', args);
      if (!dialog.open || id !== revision) return;
      snapshot = md ? {category:'docs', stem:args.collection || $('name').value.trim() || '接口文档', ext:'md', content:data.markdown}
        : {category:'other', stem:data.filename.replace(/\.json$/i, ''), ext:'json', content:data.content, exchange:args};
      result.append(element('h3', '', '导出预览'));
      for (const warning of data.warnings || []) result.append(element('p', 'import-warning', warning));
      result.append(element('pre', 'docs-markdown', snapshot.content));
      status.textContent = '请核对预览后保存';
      copyDoc.hidden = !md;
      save.disabled = false;
      result.scrollIntoView({block:'nearest'});
    } catch (error) {
      if (id === revision) status.textContent = error.message;
    } finally {
      if (id === revision) preview.disabled = false;
    }
  }));
  const copyDoc = button('复制 Markdown', 'link', () => perform(() => copy(snapshot.content)), 'copy');
  const save = button('保存文件', 'primary', () => perform(() => window.saveOutput(snapshot), save), 'save');
  fields.onchange = reset;
  actions.append(status, copyDoc, preview, save);
  target.choose('apifox');
  dialog.showModal();
}

function importDialog() {
  const {dialog, content, actions, close} = docsDialog('import-dialog', '导入数据');
  const formats = transferSection(content, '导入 API 数据', '选择数据源格式，或让 Apitty 自动识别。导入只追加接口，不覆盖已有内容，也不执行脚本。');
  const target = formatCards(formats, [
    ['auto', '自动识别', 'JSON / YAML', 'search'],
    ['openapi', 'OpenAPI / Swagger', 'OpenAPI 3 · Swagger 2', 'globe'],
    ['postman', 'Postman', 'Collection 2.x', 'flow'],
    ['apifox', 'Apifox', '项目 JSON', 'send']
  ], key => {
    const jsonOnly = key === 'apifox' || key === 'postman';
    file.accept = jsonOnly ? '.json' : '.json,.yaml,.yml';
    fileHint.textContent = `${jsonOnly ? 'JSON' : 'JSON / YAML'} · 最多 2 MiB`;
    source.placeholder = {
      auto:'粘贴项目文件内容，点击「预览」识别格式',
      apifox:'粘贴含 apiCollection 的 Apifox 项目 JSON',
      postman:'粘贴含 item 的 Postman Collection JSON',
      openapi:'粘贴含 paths 的 OpenAPI 或 Swagger 文档'
    }[key];
    reset();
  });
  const inputSection = transferSection(content, '数据来源');
  const area = element('div','import-inputs');
  const file = element('input');
  file.type = 'file';
  file.id = 'import-file';
  file.hidden = true;
  const select = button('', 'import-select', () => file.click(), 'import');
  const fileName = element('strong', 'truncate', '选择文件');
  const fileHint = element('small');
  select.append(fileName, fileHint);
  area.append(file, select);
  const source = docInput(area, 'textarea', 'import-source', '或粘贴内容', '');
  inputSection.append(area);
  const settings = transferSection(content, '导入设置');
  const panel = element('div', 'transfer-panel');
  const fields = element('div', 'row fields');
  const group = docInput(fields, 'input', 'import-group', '目标文件夹（可选）', '保留原分组');
  const base = docInput(fields, 'input', 'import-base', '基础地址（可选）', '相对路径默认用 {{base_url}}');
  group.setAttribute('list', 'collection-names');
  group.maxLength = 100;
  const result = element('div', 'import-result');
  result.setAttribute('role', 'status');
  const prefix = element('label', 'import-prefix');
  const useBase = element('input');
  useBase.type = 'checkbox';
  useBase.checked = true;
  base.disabled = true;
  useBase.id = 'import-use-base';
  prefix.append(useBase, '使用环境前置 URL（单一来源改为 {{base_url}} + 接口路径）');
  panel.append(fields, prefix);
  settings.append(panel);
  content.append(result);
  const status = element('span', 'spacer', '');
  status.setAttribute('role', 'status');
  const preview = button('预览', 'border', () => run(false));
  const submit = button('导入', 'primary', () => run(true));
  actions.append(status, preview, submit);
  let pending = false;
  let checked;
  function reset() {
    checked = undefined;
    submit.disabled = true;
    submit.textContent = '导入';
    result.replaceChildren();
    status.textContent = '预览并核对转换结果后再导入';
  }
  function busy(value) {
    pending = value;
    target.disable(value);
    for (const input of [source, select, close, base, group, preview, useBase]) input.disabled = value;
    base.disabled = value || useBase.checked;
    submit.disabled = value || !checked;
  }
  function args() {
    // Let Rust parse the original text so large integer examples stay exact.
    const document = source.value.trim();
    if (!document) throw new Error('请选择导出文件或粘贴内容。');
    return {document, base_url: useBase.checked ? '' : base.value.trim(), collection: group.value.trim(), use_base_url: useBase.checked};
  }
  file.onchange = () => perform(async () => {
    const picked = file.files[0];
    if (!picked || pending) return;
    reset();
    file.value = source.value = '';
    fileName.textContent = picked.name;
    if (picked.size > 2 * 1024 * 1024) throw new Error('文件超过 2 MiB，请拆分后导入。');
    busy(true);
    try { source.value = await picked.text(); } finally { busy(false); }
    run(false);
  });
  source.oninput = () => { fileName.textContent = '选择文件'; reset(); };
  base.oninput = group.oninput = reset;
  useBase.onchange = () => { base.disabled = useBase.checked; reset(); };
  dialog.oncancel = event => { if (pending) event.preventDefault(); };
  target.choose('auto');
  dialog.showModal();
  function run(write) {
    if (pending || (write && !checked)) return;
    perform(async () => {
      const input = write ? checked : args();
      reset();
      busy(true);
      status.textContent = write ? '正在导入…' : '正在解析…';
      try {
        const data = await call(write ? 'import_collection' : 'preview_import', input);
        if (write) {
          dialog.close();
          selectSidebar(false);
          notify(`已导入 ${data.imported} 个接口，跳过 ${data.skipped} 个。`);
          return;
        }
        if (target.value !== 'auto' && target.value !== data.format.toLowerCase()) {
          status.textContent = `识别为 ${data.format}，请切换对应卡片或选择自动识别后重新预览。`;
          return;
        }
        result.append(element('h3', '', '导入预览'));
        status.textContent = `${data.format} · ${data.count} 个可导入，跳过 ${data.skipped} 个`;
        if (input.use_base_url && data.base_urls?.length === 1) {
          result.append(element('p', '', '建议在环境中设置 base_url：' + data.base_urls[0] + '。导入不会修改环境。'));
        }
        for (const warning of data.warnings) {
          const skipped = data.skipped_items.filter(item => item.reason === warning).map(item => item.index);
          const detail = skipped.length ? `（第 ${skipped.join('、')} 项）` : '';
          result.append(element('p', 'import-warning', warning + detail));
        }
        if (data.skipped > data.skipped_items.length) result.append(element('p', '', '仅列出前 50 个跳过项的序号。'));
        for (const item of data.items) {
          const row = element('div', 'row import-entry');
          if (item.needs_input) {
            const note = element('small', 'import-warning', '待补全');
            note.title = item.missing_files.length ? '附件：' + item.missing_files.join('、') : '请添加表单字段或附件';
            row.append(note);
          }
          row.append(methodLabel(item.method), element('strong', 'truncate', item.name),
            element('span', 'truncate', item.collection));
          const url = element('code', 'truncate', item.url);
          url.title = item.url;
          row.append(url);
          result.append(row);
        }
        if (data.count) {
          checked = input;
          submit.textContent = `导入 ${data.count} 个`;
        }
        result.scrollIntoView({block: 'nearest'});
      } catch (error) {
        status.textContent = write ? '请检查已保存的请求后再重试' : '预览失败';
        throw error;
      } finally { busy(false); }
    });
  }
}

const transferActions = element('div', 'row transfer-actions');
const openImport = $('open-import');
openImport.replaceWith(transferActions);
openImport.replaceChildren(icon('import'), '导入数据');
openImport.onclick = importDialog;
const openExport = button('导出数据', 'border', exchangeDialog, 'import');
openExport.id = 'open-export';
transferActions.append(openImport, openExport);
