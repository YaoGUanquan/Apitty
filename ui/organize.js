const organizer = (() => {
  const list = $('sidebar-list'), menu = $('library-menu'), dialog = $('folder-dialog');
  let folders = [], revision = 0, editing = false, sortable = false, drag, marker;

  function arrange(rows, layout) {
    revision = layout.revision;
    const groups = new Map(layout.folders.map(name => [name, []]));
    for (const row of rows) {
      if (!groups.has(row.collection)) groups.set(row.collection, []);
      groups.get(row.collection).push(row);
    }
    folders = [...groups.keys()];
    for (const [name, group] of groups) {
      if (!Object.hasOwn(layout.order, name)) continue;
      const rank = new Map(layout.order[name].map((id,i) => [id,i]));
      group.sort((a,b) => (rank.get(a.id) ?? Infinity) - (rank.get(b.id) ?? Infinity));
    }
    return [...groups.values()].flat();
  }

  async function edit(change, expected = revision) {
    if (editing || expected !== revision) throw new Error('请求集已变更，请同步后重试。');
    const ids = new Set(change.ids || [change.id].filter(Boolean));
    if (tabs.some(tab => ids.has(tab.id) && (tab.saving || tab.busy || tab.uploading))) {
      throw new Error('请求正在操作中，请稍后重试。');
    }
    editing = true;
    try {
      await call('library_edit', {revision:expected, change});
      if (change.action === 'move') {
        const tab = tabs.find(t => t.id === change.id);
        if (tab && change.from !== change.target) {
          if (tab === current && $('collection').value === change.from) $('collection').value = change.target;
          if (tab.draft.collection === change.from) tab.draft.collection = change.target;
          if (tab === current && tab.mode === 'document') design.render();
        }
        closedGroups.delete(change.target);
      } else if (change.action === 'delete') {
        closedGroups.delete(change.name);
        library.apply({request_ids:change.ids});
      } else if (change.action === 'create') {
        $('search-input').value = '';
        closedGroups.delete(change.name);
      }
      dialog.close();
      await refresh();
    } finally {
      editing = false;
    }
  }

  function folderDialog(row) {
    const expected = revision, field = $('folder-name'), choice = $('folder-target');
    const submit = $('folder-submit');
    $('folder-title').textContent = row ? `移动「${row.name}」` : '新建文件夹';
    $('folder-choice').hidden = !row;
    $('folder-create').hidden = !!row;
    submit.textContent = row ? '移动' : '创建';
    field.value = '';
    choice.replaceChildren(...folders.filter(name => name !== row?.collection).map(name => new Option(name, name)));
    submit.onclick = () => perform(async () => {
      if (row) {
        await edit({action:'move',id:row.id,from:row.collection,target:choice.value,after:false}, expected);
      } else {
        const name = field.value.trim();
        if (!name) throw new Error('请填写文件夹名称');
        await edit({action:'create',name}, expected);
      }
    }, submit);
    dialog.showModal();
    (row ? choice : field).focus();
  }
  $('folder-name').onkeydown = e => {
    if (e.key === 'Enter' && !e.isComposing) $('folder-submit').click();
  };
  $('new-folder').onclick = () => folderDialog();

  function show(x, y, entry, keys, label) {
    menu.replaceChildren();
    function action(name, symbol, run, style = '') {
      const item = button(name, style, () => {
        menu.hidePopover();
        perform(run);
      }, symbol);
      menu.append(item);
      return item;
    }
    action('新建接口', 'add', () => {
      if (!entry) return openTab({mode:'edit'});
      openTab({mode:'edit',request:{collection:entry.collection}});
      $('name').focus();
    });
    action('新建文件夹', 'folder', () => folderDialog());
    if (entry?.id) {
      const move = action('移动到文件夹…', 'flow', () => folderDialog(entry));
      move.disabled = folders.length < 2;
      if (move.disabled) move.title = '请先新建另一个文件夹';
    }
    if (entry && !entry.id && sortable) {
      const expected = revision;
      action('删除文件夹', 'trash', async () => {
        if (await confirmAction(`删除文件夹「${entry.collection}」？`,
          `将同时删除其中的 ${keys.length} 个请求。历史和未保存的编辑会保留，引用这些请求的测试需要重新配置。此操作无法撤销。`)) {
          await edit({action:'delete',name:entry.collection,ids:keys}, expected);
        }
      }, 'danger');
    } else if (keys) {
      action(entry ? entry.id ? '删除接口' : '删除匹配请求' : keys.length > 1 ? '删除全部示例' : '删除示例',
        'trash', () => library.remove(keys, label, false), 'danger');
    }
    menu.showPopover();
    menu.style.left = `${Math.max(4, Math.min(x, innerWidth - menu.offsetWidth - 6))}px`;
    menu.style.top = `${Math.max(4, Math.min(y, innerHeight - menu.offsetHeight - 6))}px`;
    menu.firstElementChild.focus();
  }

  menu.onkeydown = event => {
    const buttons = [...menu.querySelectorAll('button:enabled')];
    const index = buttons.indexOf(document.activeElement);
    if (['ArrowUp','ArrowDown'].includes(event.key)) {
      event.preventDefault();
      buttons[(index + (event.key === 'ArrowUp' ? -1 : 1) + buttons.length) % buttons.length].focus();
    }
  };

  function clearMarker() {
    if (marker) delete marker.dataset.drop;
    marker = null;
  }
  function endDrag() {
    clearMarker();
    drag = null;
  }
  function dragHandlers(node, entry) {
    node.draggable = true;
    node.ondragstart = event => {
      drag = entry;
      event.dataTransfer.effectAllowed = 'move';
      event.dataTransfer.setData('text/plain', '');
    };
    node.ondragend = endDrag;
    node.ondragleave = event => {
      if (marker === node && !node.contains(event.relatedTarget)) clearMarker();
    };
    node.ondragover = node.ondrop = event => {
      if (!drag || entry === drag || (!drag.id && entry.id)) return;
      event.preventDefault();
      const rect = node.getBoundingClientRect();
      const into = drag.id && !entry.id;
      const after = event.clientY > rect.top + rect.height / 2;
      if (event.type === 'dragover') {
        event.dataTransfer.dropEffect = 'move';
        clearMarker();
        marker = node;
        node.dataset.drop = into ? 'into' : after ? 'after' : 'before';
        return;
      }
      const target = entry.collection;
      const change = drag.id
        ? {action:'move',id:drag.id,from:drag.collection,target,anchor:entry.id,after}
        : {action:'folder',name:drag.collection,target,after};
      endDrag();
      perform(() => edit(change));
    };
  }

  function bind(host, node, entry, keys, label) {
    const control = button(`${label}更多操作`, 'icon library-control more-actions', () => {
      const rect = control.getBoundingClientRect();
      show(rect.left, rect.bottom, entry, keys, label);
    }, 'more');
    host.append(control);
    host.oncontextmenu = event => {
      event.preventDefault();
      event.stopPropagation();
      show(event.clientX, event.clientY, entry, keys, label);
    };
    if (entry && sortable) dragHandlers(node, entry);
  }

  function begin(active, canSort) {
    endDrag();
    menu.hidePopover();
    sortable = active && canSort;
    list.oncontextmenu = active ? event => {
      event.preventDefault();
      show(event.clientX, event.clientY);
    } : null;
  }
  return {arrange, begin, bind, get folders() { return folders; }, get editing() { return editing; }};
})();
