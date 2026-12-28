// Saved requests and runs use numeric IDs on separate pages. Built-in
// examples use method names, even when a saved group has the same name.
const library = (() => {
  const manage = $('manage-library'), removeSelected = $('delete-selected');
  const all = $('select-library'), selected = new Set();
  let selecting = false, deleting = false;
  let checks = [];

  function reset() {
    selecting = false;
    selected.clear();
  }

  function updateChecks() {
    for (const [box, keys] of checks) {
      let count = 0;
      for (const key of keys) if (selected.has(key)) count++;
      box.checked = count > 0 && count === keys.length;
      box.indeterminate = count > 0 && count < keys.length;
    }
    removeSelected.disabled = !selected.size;
    removeSelected.textContent = `删除所选 (${selected.size})`;
  }

  function bind(box, keys) {
    checks.push([box, keys]);
    box.onchange = () => {
      for (const key of keys) {
        if (box.checked) selected.add(key);
        else selected.delete(key);
      }
      updateChecks();
    };
  }

  function begin(rows, samples, search) {
    organizer.begin(!selecting && !showingHistory, !search);
    checks = [];
    manage.disabled = !selecting && !rows.length && !samples.length;
    manage.textContent = selecting ? '取消' : '批量删除';
    manage.setAttribute('aria-pressed', String(selecting));
    $('library-actions').hidden = !selecting;
    $('clear-history').hidden = !showingHistory || selecting;
    if (!selecting) return;
    const ids = rows.map(row => row.id);
    const available = new Set([...ids, ...samples]);
    for (const key of selected) if (!available.has(key)) selected.delete(key);
    // Selecting every saved request must not also remove the built-in examples.
    $('select-library-label').textContent = search ? '全选匹配项'
      : showingHistory ? '全选已加载' : ids.length ? '全选请求' : '全选示例';
    all.disabled = !available.size;
    bind(all, ids.length ? ids : samples);
  }

  function wrap(node, keys, label, group = false, entry) {
    const host = element('div', group ? 'library-group' : 'library-row');
    host.append(node);
    if (selecting) {
      if (!keys.length) return host;
      const control = element('label', 'library-control');
      const box = element('input');
      box.type = 'checkbox';
      box.setAttribute('aria-label', `选择${label}`);
      bind(box, keys);
      control.append(box);
      host.append(control);
      if (!group) node.onclick = () => box.click();
    } else if (!showingHistory) {
      organizer.bind(host, group ? node.querySelector('summary') || node : node, entry, keys, label);
    } else {
      const control = button(`删除${label}`, 'icon library-control',
        () => perform(() => remove(keys, label), control), 'trash');
      host.append(control);
    }
    return host;
  }

  function apply({request_ids = [], run_ids = [], samples = []}, clearHistory = false) {
    const saved = new Set(request_ids), runs = new Set(run_ids);
    requests = requests.filter(row => !saved.has(row.id));
    if (clearHistory || runs.size) {
      historyRefreshId++;
      historyMessage = '';
      historyRows = clearHistory ? [] : historyRows.filter(row => !runs.has(row.id));
      if (!historyRows.length) moreHistory = false;
    }
    sampleMethods = sampleMethods.filter(method => !samples.includes(method));
    $('sample-hint').hidden = !sampleMethods.length;
    const previous = tabs.indexOf(current);
    for (let i = tabs.length - 1; i >= 0; i--) {
      const tab = tabs[i];
      if (tab.run && (clearHistory || runs.has(tab.run.id))) tab.run = null;
      const deleted = saved.has(tab.id);
      if (!deleted && !samples.includes(tab.sampleMethod)) continue;
      tab.sampleMethod = undefined;
      tab.id = undefined;
      if (tab.dirty || tab.busy || tab.uploading || tab.saving || (!deleted && tab.run)) {
        tab.dirty = true;
      } else {
        tabs.splice(i, 1);
      }
    }
    if (!tabs.includes(current)) {
      current = undefined;
      if (tabs.length) selectTab(tabs[previous] || tabs.at(-1));
      else openTab();
    } else {
      $('delete').hidden = !current.id;
      renderTabs();
      renderResult();
    }
    renderSidebar();
  }

  async function remove(keys, label, history = showingHistory) {
    if (deleting || !keys.length) return;
    const ids = keys.filter(key => typeof key === 'number');
    const samples = keys.filter(key => typeof key === 'string');
    const args = history ? {run_ids: ids} : {request_ids: ids, samples};
    const saved = new Set(args.request_ids);
    if (saved.size) {
      const groups = new Set(requests.filter(row => saved.has(row.id)).map(row => row.collection));
      if (groups.size === 1) args.collection = [...groups][0];
    }
    const summary = [];
    if (ids.length) summary.push(history ? `${ids.length} 条历史记录` : `${ids.length} 个已保存请求`);
    if (samples.length) summary.push(`${samples.length} 个内置示例`);
    const note = history ? '已保存的请求会保留。'
      : ids.length ? '历史记录会保留，引用已删除请求的测试需要重新配置。未保存的修改会保留为草稿。'
      : '已保存的请求和历史记录会保留。';
    if (!await confirmAction(label ? `删除${label}？` : '删除所选条目？',
      `将删除 ${summary.join('、')}。${note}此操作无法撤销。`)) return;
    if (tabs.some(tab => saved.has(tab.id) && (tab.saving || tab.uploading || tab.busy))) {
      return notify('所选请求正在操作中，请稍后重试。');
    }
    deleting = true;
    try {
      const result = await call('delete_items', args);
      reset();
      apply(args);
      notify(`已删除 ${result.deleted} 项`);
      await refresh();
    } finally {
      deleting = false;
    }
  }

  manage.onclick = () => {
    if (selecting) reset();
    else selecting = true;
    renderSidebar();
  };
  removeSelected.onclick = () => perform(() => remove([...selected]));
  return {begin, wrap, updateChecks, reset, apply, remove};
})();
