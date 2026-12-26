;(() => {
  const {register, call} = window.delivery;
  const labels = {default: '默认目录', reports: '测试报告', docs: '接口文档', cases: '用例与数据', other: '其他导出'};
  const examples = {default: 'apitty.json', reports: '版本验收.md', docs: '接口说明.md', cases: '回归用例.json', other: 'apitty-flows.har'};
  const box = (cls, ...nodes) => {
    const node = element('div', cls);
    node.append(...nodes);
    return node;
  };
  const field = (name, value = '') => {
    const input = element('input');
    input.setAttribute('aria-label', name);
    input.autocomplete = 'off';
    input.spellcheck = false;
    input.value = value;
    return input;
  };
  const status = () => {
    const node = element('div', 'out-message');
    node.setAttribute('role', 'status');
    return node;
  };
  const action = (text, message, task, style = 'border') => {
    const node = button(text, style, async () => {
      message.textContent = '';
      message.classList.remove('out-error');
      node.disabled = true;
      try { await task(); }
      catch (e) {
        message.textContent = e.message;
        message.classList.add('out-error');
      } finally { node.disabled = false; }
    });
    return node;
  };
  function modal(title) {
    const dialog = element('dialog', 'out-dialog');
    dialog.setAttribute('aria-label', title);
    const body = box('dialog-content');
    const message = status();
    const actions = box('actions');
    dialog.append(box('row', element('h2', '', title), button('关闭', 'icon', () => dialog.close(), 'close')), body, message, actions);
    document.body.append(dialog);
    dialog.addEventListener('close', () => dialog.remove());
    return {dialog, body, message, actions};
  }
  function choose(input) {
    const {dialog, body, message, actions} = modal('选择保存目录');
    const path = field('输入目录后按回车', input.value.trim() || input.placeholder);
    const rows = box('out-folders');
    let selected, version = 0;
    async function load(directory) {
      const current = ++version;
      selected = null;
      use.disabled = true;
      rows.textContent = '正在读取目录…';
      message.textContent = '';
      try {
        const data = await call('output_browse', {directory});
        if (version !== current || !dialog.open) return;
        path.value = selected = data.directory;
        use.disabled = false;
        rows.replaceChildren();
        if (data.parent) rows.append(button('↑ 上级目录', '', () => load(data.parent)));
        for (const child of data.children) {
          rows.append(button(child.split(/[/\\]/).pop(), '', () => load(child)));
        }
        if (!data.children.length) rows.append(element('p', '', '没有子目录'));
        if (data.truncated) rows.append(element('p', '', '仅展示部分目录，可直接输入完整路径。'));
      } catch (e) {
        if (version === current) rows.textContent = e.message;
      }
    }
    const go = () => load(path.value.trim());
    path.onkeydown = event => { if (event.key === 'Enter' && !event.isComposing) go(); };
    path.oninput = () => { ++version; use.disabled = true; };
    const use = button('选择此目录', 'primary', () => {
      input.value = selected;
      input.dispatchEvent(new Event('input'));
      dialog.close();
    });
    body.append(box('out-row', path, button('转到', 'border', go)), rows);
    actions.append(button('个人目录', 'border', () => load('')), use);
    dialog.showModal();
    go();
  }
  function creation() {
    const input = element('input');
    input.type = 'checkbox';
    const label = element('label', 'out-checkbox');
    label.append(input, '创建缺失目录');
    return {input, label};
  }
  function history(root) {
    let items = [];
    const message = status();
    const rows = box('out-list');
    const search = field('搜索保存记录');
    search.placeholder = '搜索文件名、目录或日期';
    const filter = element('select');
    filter.setAttribute('aria-label', '文件类别');
    filter.append(new Option('所有类别', ''));
    for (const key of Object.keys(labels).slice(1)) filter.append(new Option(labels[key], key));
    function render() {
      rows.replaceChildren();
      const query = search.value.trim().toLowerCase();
      for (const item of items) {
        const date = new Date(item.timestamp).toLocaleString('zh-CN');
        if (filter.value && item.category !== filter.value) continue;
        if (!`${item.path} ${date}`.toLowerCase().includes(query)) continue;
        const name = element('strong', '', item.filename);
        const meta = element('small', '', `${labels[item.category]} · ${date} · ${item.bytes} B`);
        const note = item.exists ? '' : '文件不存在或暂时无法访问';
        const folder = action('打开目录', message, () => call('output_open', {directory: item.directory}));
        rows.append(box('out-record', box('out-record-data', name, meta, element('code', '', item.path),
          element('span', 'out-error', note)), folder));
      }
      if (!rows.childElementCount) rows.append(element('p', '', items.length ? '没有匹配的记录。' : '此工作区暂无保存记录。'));
    }
    async function refresh() {
      items = (await call('output_history')).items;
      render();
    }
    search.oninput = filter.onchange = render;
    const refreshButton = action('刷新', message, refresh);
    root.append(box('out-section', element('h3', '', '保存记录'),
      element('p', '', '最近 200 次本地保存。清理运行历史不会删除文件。浏览器下载由浏览器管理。'),
      box('out-row', search, filter, refreshButton), message, rows));
    refreshButton.click();
  }
  register('outputs', '设置 · 存储位置', async root => {
    const state = await call('output_settings');
    const message = status();
    const create = creation();
    const section = box('out-section', element('h3', '', '保存到本机'),
      element('p', '', '分类留空时使用默认目录。修改只影响当前工作区今后的保存，不会移动旧文件。'));
    const fields = {}, examplesUI = {};
    const actual = key => fields[key].value.trim() || fields.default.value.trim() || state.original;
    function preview() {
      for (const key of Object.keys(fields)) {
        const path = actual(key);
        fields[key].placeholder = key === 'default' ? state.original : actual('default');
        examplesUI[key].textContent = path + (path.endsWith(state.separator) ? '' : state.separator) + examples[key];
      }
    }
    for (const [key, label] of Object.entries(labels)) {
      const input = fields[key] = field(label, state.folders[key]);
      const sample = examplesUI[key] = element('code', 'out-example');
      input.oninput = preview;
      section.append(box('out-field', element('strong', '', label),
        box('out-row', input, button('选择', 'border', () => choose(input)),
          action('打开', message, () => call('output_open', {directory: actual(key)})),
          button('重置', '', () => { input.value = ''; preview(); })), sample));
    }
    preview();
    const save = action('保存设置', message, async () => {
      const folders = Object.fromEntries(Object.entries(fields).map(([key, el]) => [key, el.value.trim()]));
      await call('output_configure', {folders, create_missing: create.input.checked});
      create.input.checked = false;
      message.textContent = '设置已保存，工作台与 MCP 均按新目录保存。';
    }, 'primary');
    section.append(message, box('out-row out-actions', create.label, button('全部恢复默认', 'border', () => {
      for (const input of Object.values(fields)) input.value = '';
      preview();
      message.textContent = '已重置预览，点击「保存设置」生效。';
    }), save));
    root.replaceChildren(section);
    history(root);
  });

  window.saveOutput = async ({category, stem, ext, content, exchange}) => {
    const state = await call('output_settings');
    const {dialog, body, actions, message} = modal(`保存${labels[category]}`);
    const target = state.effective[category];
    const directory = field('本次保存目录', target);
    const filename = field('文件名', String(stem).replace(/[/\\:*?"<>|\x00-\x1F]/g, '_').replace(/^\.+|\.+$/g, '').slice(0, 60) || 'apitty');
    const create = creation();
    body.append(element('p', '', '文件名'), box('out-row', filename, element('code', '', `.${ext}`)),
      element('p', '', '本次保存目录'), box('out-row', directory, button('选择', 'border', () => choose(directory))),
      element('p', '', '另存到其他目录不会修改默认值。同名文件会自动编号。'), create.label);
    const payload = () => ({category, stem: filename.value.trim(), ext, content, exchange});
    let saved;
    const submit = action('保存', message, async () => {
      const args = payload();
      if (!directory.value.trim()) throw new Error('请选择本次保存目录');
      if (directory.value.trim() !== target || create.input.checked) {
        args.directory = directory.value.trim();
        args.create_missing = create.input.checked;
      } else args.expected_directory = target;
      saved = await call('output_save_as', args);
      body.replaceChildren(element('h3', '', '文件已保存'), element('code', 'out-example', saved.path));
      message.textContent = saved.warning || '';
      actions.replaceChildren(action('打开目录', message, () => call('output_open', {directory: saved.directory})),
        button('完成', 'primary', () => dialog.close()));
    }, 'primary');
    directory.oninput = () => { submit.textContent = directory.value.trim() === target ? '保存' : '另存为'; };
    const download = action('浏览器下载', message, async () => {
      const result = await call('output_download', payload());
      const link = element('a');
      link.href = URL.createObjectURL(new Blob([result.content], {type: ext === 'md' ? 'text/markdown;charset=utf-8' : 'application/json'}));
      link.download = result.filename;
      body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    });
    actions.append(download, button('取消', 'border', () => dialog.close()), submit);
    dialog.showModal();
    return new Promise(resolve => dialog.addEventListener('close', () => resolve(saved), {once:true}));
  };
})();
