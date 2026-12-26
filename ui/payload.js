// File contents never enter a tab draft. Only bounded slices cross the local API.
function payloadDraft(request) {
  const files = request.files || [];
  return {
    body: request.body ?? '', bodyType: request.body_type || 'json',
    files, fields: Object.entries(request.fields || {}),
    requiredFiles: request.missing_files?.length ? [...files.map(f => f.field), ...request.missing_files] : []
  };
}

function readPayload() {
  const files = Array.from($('attachment-list').children, row => ({
    id: row.dataset.id, size: Number(row.dataset.size),
    field: row.querySelector('.file-field').value,
    filename: row.querySelector('.file-name').value,
    mime: row.querySelector('.file-mime').value
  }));
  return {
    body: $('body-input').value, bodyType: $('body-type').value,
    files, fields: readRows('multipart-fields'), requiredFiles: current.draft.requiredFiles
  };
}

function missingUploads(d) {
  if (d.bodyType === 'binary') return d.files.length ? [] : ['file'];
  if (d.bodyType !== 'multipart') return [];
  const counts = new Map();
  for (const {field} of d.files) counts.set(field, (counts.get(field) || 0) + 1);
  return d.requiredFiles.filter(field => {
    if (!counts.get(field)) return true;
    counts.set(field, counts.get(field) - 1);
    return false;
  });
}

function payloadRequest(d) {
  if (current.uploading) throw new Error('文件仍在导入，请稍后重试');
  const multipart = d.bodyType === 'multipart';
  const binary = d.bodyType === 'binary';
  if (binary && d.files.length > 1) throw new Error('二进制请求只能选择一个文件');
  return {
    body_type: d.bodyType,
    body: binary || multipart || d.bodyType === 'none' ? null : d.body || null,
    fields: multipart ? toObject(d.fields, '表单字段') : {},
    files: binary && d.files.length ? [{...d.files[0], field: 'file'}] : multipart ? d.files : [],
    missing_files: missingUploads(d)
  };
}

function payloadIndicators() {
  const kind = $('body-type').value;
  const multipart = kind === 'multipart';
  const fileMode = multipart || kind === 'binary';
  const files = $('attachment-list').childElementCount;
  $('body-type').disabled = !!current.uploading;
  $('body-input').hidden = fileMode || kind === 'none';
  $('body-input').placeholder = {
    json: '{\n  "name": "Apitty"\n}', xml: '<item>{{name}}</item>',
    text: '输入文本', form: 'name=Apitty&lang=zh'
  }[kind] || '';
  $('payload-empty').hidden = kind !== 'none';
  $('format').hidden = kind !== 'json';
  $('payload-files').hidden = $('attach-file').hidden = $('recent-attachments').hidden = !fileMode;
  $('recent-attachments').disabled = !!current.uploading;
  $('payload-files').classList.toggle('binary', !multipart);
  $('attach-file').disabled = !!current.uploading || files >= (multipart ? 8 : 1);
  $('file-picker').multiple = multipart;
  $('payload-progress').textContent = current.uploading || '';
  $('multipart-fields').hidden = !multipart;
  if (fileMode) {
    const missing = missingUploads(readPayload());
    $('file-info').textContent = (missing.length ? `发送前请补充附件：${missing.join('、')}。` : '')
      + (multipart ? '可添加普通字段和最多 8 个文件。' : '按原始字节发送 1 个文件。')
      + '合计上限 64 MiB。选中即保存在本地，移除引用不会删除文件。可在「本次导入」管理。';
    return files + (multipart ? readRows('multipart-fields').filter(([k, v]) => k || v).length : 0);
  }
  return kind !== 'none' && $('body-input').value ? '•' : '';
}

function renderPayload(d) {
  $('body-input').value = d.body;
  $('body-type').value = d.bodyType;
  $('attachment-list').replaceChildren(...d.files.map(attachmentRow));
  createPairs('multipart-fields', d.fields, '表单字段名', '字段值', '添加普通字段');
}

function attachmentRow(file) {
  const row = element('div', 'attachment-row');
  row.dataset.id = file.id;
  row.dataset.size = file.size;
  function editor(label, cls, value) {
    const node = element('label', '', label);
    const input = element('input', cls);
    input.value = value;
    input.spellcheck = false;
    input.autocomplete = 'off';
    node.append(input);
    return node;
  }
  function detach() {
    row.remove();
    $('payload-files').dispatchEvent(new Event('input', {bubbles: true}));
  }
  const size = element('small', '', file.size < 1024 ? `${file.size} B` : `${(file.size / 1024).toFixed(1)} KiB`);
  size.title = `附件 ID：${file.id}`;
  row.append(editor('字段名', 'file-field', file.field), editor('文件名', 'file-name', file.filename),
    editor('MIME 类型', 'file-mime', file.mime), size,
    button('移除附件引用', 'icon', detach, 'close'));
  return row;
}

function base64Slice(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result.split(',')[1]);
    reader.onerror = () => reject(new Error('读取文件失败'));
    reader.readAsDataURL(blob);
  });
}

async function importAttachments(files) {
  const tab = current;
  const draft = capture();
  const missing = missingUploads(draft);
  const size = items => items.reduce((total, item) => total + item.size, 0);
  const total = size(files);
  if (draft.files.length + files.length > (draft.bodyType === 'binary' ? 1 : 8) ||
      size(draft.files) + total > 64 * 1024 * 1024) {
    throw new Error('附件超限：二进制 1 个，multipart 最多 8 个，合计不超过 64 MiB');
  }
  let done = 0;
  tab.uploading = '正在导入…';
  payloadIndicators();
  try {
    for (const file of files) {
      let id, offset = 0;
      try {
        do {
          const end = Math.min(offset + 512 * 1024, file.size);
          const data_base64 = await base64Slice(file.slice(offset, end));
          const chunk = await call('upload_attachment', {id, offset, data_base64, complete: end === file.size});
          id = chunk.id;
          if (chunk.size !== end) throw new Error('文件大小不一致，请重新导入');
          offset = end;
          tab.uploading = `正在导入 ${Math.round(100 * (done + offset) / (total || 1))}%`;
          if (tab === current) $('payload-progress').textContent = tab.uploading;
        } while (offset < file.size);
      } catch (error) {
        if (id) await call('delete_attachment', {id}).catch(() => {});
        throw error;
      }
      const zip = /\.zip$/i.test(file.name);
      const item = {
        id, size: file.size, filename: file.name, field: missing.shift() || 'file',
        mime: zip ? 'application/zip' : file.type || 'application/octet-stream'
      };
      recentAttachments.set(id, {item, status: '未发送或保存'});
      done += file.size;
      if (tab === current) {
        $('attachment-list').append(attachmentRow(item));
        $('payload-files').dispatchEvent(new Event('input', {bubbles: true}));
      } else {
        tab.draft.files.push(item);
        tab.dirty = true;
        tab.revision++;
        renderTabs();
      }
    }
  } finally {
    tab.uploading = '';
    if (tab === current) payloadIndicators();
  }
}

const recentAttachments = new Map();

function markToolAttachments(name, args) {
  if (!recentAttachments.size) return;
  if (name === 'assistant_execute') {
    name = args.name;
    args = args.arguments;
  }
  if (!['save_request', 'send_request', 'run_batch', 'run_cases', 'start_load_test'].includes(name)) return;
  const requests = args.requests || [args.request];
  for (const file of requests.flatMap(request => request?.files || [])) {
    const entry = recentAttachments.get(file.id);
    if (entry) {
      entry.item = {...entry.item, ...file, size: entry.item.size};
      if (entry.status !== '已保存') entry.status = name === 'save_request' ? '已保存' : '已用于请求';
    }
  }
}

$('recent-attachments').onclick = () => {
  const host = $('recent-files');
  const active = readPayload();
  const used = new Set(tabs.flatMap(tab => (tab === current ? active : tab.draft).files.map(f => f.id)));
  const pending = tabs.some(tab => tab.busy || tab.saving || tab.uploading);
  const size = active.files.reduce((sum, file) => sum + file.size, 0);
  const max = active.bodyType === 'binary' ? 1 : 8;
  host.replaceChildren();
  if (!recentAttachments.size) host.append(element('p', '', '本窗口尚未导入文件。'));
  for (const {item, status} of Array.from(recentAttachments.values()).reverse()) {
    const line = element('div', 'row recent-attachment');
    const info = element('div', 'spacer');
    info.append(element('strong', '', item.filename), element('small', '', `${status} · ${item.size} B`),
      element('code', '', item.id));
    const reuse = button('加入请求', 'subtle', () => {
      $('attachment-list').append(attachmentRow({...item, field: missingUploads(active)[0] || item.field}));
      $('payload-files').dispatchEvent(new Event('input', {bubbles: true}));
      $('attachment-dialog').close();
    });
    reuse.disabled = active.files.length >= max || size + item.size > 64 * 1024 * 1024;
    const remove = button('永久删除附件', 'icon danger', () => perform(async () => {
      if (!await confirmAction('永久删除本地附件？', `文件「${item.filename}」将被删除，其他引用它的请求将无法发送。`)) return;
      if (recentAttachments.get(item.id)?.status !== '未发送或保存') throw new Error('附件已被使用，请重新查看本次导入');
      await call('delete_attachment', {id: item.id});
      recentAttachments.delete(item.id);
      line.remove();
      notify('已删除本地附件');
    }, remove), 'trash');
    if (pending || status !== '未发送或保存' || used.has(item.id)) {
      remove.disabled = true;
      remove.title = pending ? '请等待操作完成' : '仅可删除本窗口未发送、未保存且已从所有标签移除的附件';
    }
    line.append(info, reuse, remove);
    host.append(line);
  }
  $('attachment-dialog').showModal();
};

$('attach-file').onclick = () => $('file-picker').click();
$('file-picker').onchange = () => {
  const files = [...$('file-picker').files];
  $('file-picker').value = '';
  if (files.length) perform(() => importAttachments(files));
};
