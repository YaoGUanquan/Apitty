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
      button('导出到 Apifox / Postman', 'border', exchangeDialog));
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

function exchangeDialog() {
  const {dialog, content, actions} = docsDialog('exchange-dialog', '导出到 Apifox / Postman');
  const fields = element('div', 'row fields');
  const target = docInput(fields, 'select', 'exchange-platform', '导入到', '');
  target.add(new Option('Apifox', 'apifox'));
  target.add(new Option('Postman', 'postman'));
  const scope = docInput(fields, 'select', 'exchange-scope', '导出范围', '');
  if (current.id) scope.add(new Option('当前接口（已保存版本）', 'request'));
  scope.add(new Option('已保存的分组', 'group'));
  const group = docInput(fields, 'input', 'exchange-group', '分组', '请选择分组');
  group.setAttribute('list', 'collection-names');
  group.value = $('collection').value.trim() || '默认分组';
  const guide = element('p'), result = element('div', 'import-result');
  const status = element('span','spacer');
  status.setAttribute('role', 'status');
  content.append(fields, guide, result);
  let snapshot;
  function reset() {
    group.parentElement.hidden = scope.value !== 'group';
    snapshot = null;
    save.disabled = true;
    result.replaceChildren();
    status.textContent = current.dirty ? '仅导出已保存内容，未保存的修改不会包含在内。' : '';
    guide.textContent = target.value === 'apifox'
      ? '在 Apifox 项目中选择「导入数据 → Postman」，选择导出的 Collection 2.1 JSON。'
      : '在 Postman 中点 Import，选择导出的 Collection 2.1 JSON。';
  }
  function selection() {
    const args = {format: target.value, raw: true};
    if (scope.value === 'request') args.request_id = current.id;
    else args.collection = group.value.trim();
    return args;
  }
  const preview = button('预览集合', 'border', () => perform(async () => {
    reset();
    const exchange = selection();
    const data = await call('export_collection', exchange);
    if (!dialog.open || JSON.stringify(exchange) !== JSON.stringify(selection())) return;
    for (const warning of data.warnings) result.append(element('p', 'import-warning', warning));
    result.append(element('pre', 'docs-markdown', data.content));
    snapshot = {category:'other', stem:data.filename.replace(/\.json$/i, ''), ext:'json', content:data.content, exchange};
    save.disabled = false;
  }, preview));
  const save = button('保存集合', 'primary', () => perform(() => window.saveOutput(snapshot), save));
  fields.oninput = reset;
  actions.append(status, preview, save);
  reset();
  dialog.showModal();
}

function importDialog() {
  const {dialog, content, actions, close} = docsDialog('import-dialog', '导入接口');
  content.append(element('p', '', '支持 Apifox 项目、Postman Collection 2.x 和 OpenAPI 3 / Swagger 2。只添加新请求，不覆盖已有内容，不执行脚本。'));
  const file = element('input');
  file.type = 'file';
  file.accept = '.json,.yaml,.yml';
  file.id = 'import-file';
  file.hidden = true;
  const select = button('选择文件', 'border', () => file.click(), 'folder');
  const fileName = element('span', 'truncate', 'JSON 或 YAML · 最多 2 MiB');
  const row = element('div', 'row');
  row.append(file, select, fileName);
  content.append(row);
  const source = docInput(content, 'textarea', 'import-source', '或粘贴内容', '粘贴项目导出内容，点击「预览」检查转换结果');
  const settings = element('div', 'row fields');
  const base = docInput(settings, 'input', 'import-base', '基础地址（可选）', '相对路径默认用 {{base_url}}');
  const group = docInput(settings, 'input', 'import-group', '目标分组（可选）', '保留原分组');
  group.setAttribute('list', 'collection-names');
  const result = element('div', 'import-result');
  result.setAttribute('role', 'status');
  const prefix = element('label', 'import-prefix');
  const useBase = element('input');
  useBase.type = 'checkbox';
  useBase.checked = true;
  base.disabled = true;
  useBase.id = 'import-use-base';
  prefix.append(useBase, '使用环境前置 URL（单一来源改为 {{base_url}} + 接口路径）');
  content.append(settings, prefix, result);
  const status = element('span', 'spacer');
  const preview = button('预览', 'border', () => run(false));
  const submit = button('导入', 'primary', () => run(true));
  actions.append(status, preview, submit);
  dialog.showModal();
  let pending = false;
  let checked;
  function reset() {
    checked = undefined;
    submit.disabled = true;
    submit.textContent = '导入';
    result.replaceChildren();
    status.textContent = '';
  }
  function busy(value) {
    pending = value;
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
  source.oninput = () => { fileName.textContent = '使用粘贴内容'; reset(); };
  base.oninput = group.oninput = reset;
  useBase.onchange = () => { base.disabled = useBase.checked; reset(); };
  dialog.oncancel = event => { if (pending) event.preventDefault(); };
  reset();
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

$('open-import').onclick = importDialog;
