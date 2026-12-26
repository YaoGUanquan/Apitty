// Defaults are a preview. Only explicit overrides and opt-outs belong in a template.
function requestHeaders(draft) {
  const headers = toObject(draft.headers, '请求头');
  const custom = new Set(Object.keys(headers).map(key => key.toLowerCase()));
  const multipart = draft.bodyType === 'multipart';
  if (multipart && custom.has('content-type')) {
    expandResult(false);
    editSection('headers');
    throw new Error('multipart 会自动设置 Content-Type 和边界，请移除手填的 Content-Type。');
  }
  const disabled = draft.disabledHeaders.filter(key =>
    !custom.has(key) && !(multipart && key === 'content-type'));
  return disabled.length ? {headers, disabled_default_headers: disabled} : {headers};
}

function customizeHeader(name, value) {
  const rows = readRows('header-rows');
  if (rows.some(([key]) => key.trim().toLowerCase() === name.toLowerCase())) return;
  let index = rows.findIndex(([k, v]) => !k && !v);
  if (index === -1) index = rows.length;
  rows[index] = [name, value];
  createPairs('header-rows', rows, '请求头名称', '请求头值', '添加请求头');
  const input = $('header-rows').querySelectorAll('.pair')[index + 1].children[1];
  input.dispatchEvent(new Event('input', {bubbles: true}));
  input.focus();
  input.select();
}

function defaultContentType() {
  const kind = $('body-type').value;
  if (kind === 'multipart') return 'multipart/form-data; boundary=自动生成';
  if (kind === 'binary') return $('attachment-list').querySelector('.file-mime')?.value;
  if (!$('body-input').value || kind === 'none') return;
  return {
    json: 'application/json',
    form: 'application/x-www-form-urlencoded',
    xml: 'application/xml; charset=utf-8',
    text: 'text/plain; charset=utf-8'
  }[kind];
}

function renderDefaultHeaders() {
  const host = $('default-headers');
  const details = element('details');
  details.open = host.firstElementChild?.open ?? true;
  const summary = element('summary');
  summary.append(icon('down'), '自动请求头', element('small', '', '手填同名项优先'));
  details.append(summary);
  const custom = new Set(readRows('header-rows').map(([key]) => key.trim().toLowerCase()));
  function add(name, value, {toggle = false, edit = true} = {}) {
    const key = name.toLowerCase();
    if (custom.has(key)) return;
    const row = element('div', 'default-header');
    const label = element('label');
    if (toggle) {
      const check = element('input');
      check.type = 'checkbox';
      check.checked = !current.draft.disabledHeaders.includes(key);
      row.classList.toggle('off', !check.checked);
      check.oninput = () => {
        const disabled = new Set(current.draft.disabledHeaders);
        if (check.checked) disabled.delete(key);
        else disabled.add(key);
        current.draft.disabledHeaders = [...disabled];
        row.classList.toggle('off', !check.checked);
      };
      label.append(check);
    }
    label.append(name);
    row.append(label, element('code', '', value));
    if (edit) {
      const customize = button('自定义', 'link', () => customizeHeader(name, value));
      customize.setAttribute('aria-label', `自定义 ${name}`);
      row.append(customize);
    }
    details.append(row);
  }
  const version = document.querySelector('meta[name="apitty-version"]').content;
  add('Accept', '*/*');
  add('User-Agent', `Apitty/${version}`, {toggle: true});
  add('Cache-Control', 'no-cache', {toggle: true});
  add('Accept-Encoding', custom.has('range') ? 'identity' : 'gzip');
  const type = defaultContentType();
  const multipart = $('body-type').value === 'multipart';
  if (type) add('Content-Type', type, {toggle: !multipart, edit: !multipart});
  const note = element('p', '', 'Host、Content-Length 和连接由客户端根据地址、正文和协议处理。');
  if (!custom.has('accept-encoding')) {
    note.append(custom.has('range') ? ' 使用 Range 时默认请求未压缩数据。' : ' 无需压缩时，将 Accept-Encoding 设为 identity。');
  }
  details.append(note);
  host.replaceChildren(details);
}
