// The editor displays a path; saved requests, tests and exports still use a single URL template.
const requestAddress = (() => {
  const marker = '{{base_url}}';
  const input = $('url');
  const prefix = $('address-base');
  const options = $('address-options'), preview = $('address-preview');
  const convert = $('address-convert');
  let original = '';

  function fullUrl() {
    const text = input.value.trimStart();
    return (original && original === input.value) || /^(?:[a-z][a-z\d+.-]*:|\{\{)/i.test(text);
  }

  function value() {
    const text = input.value.trim();
    if (!text || fullUrl()) return input.value;
    return marker + (/^[/?#]/.test(text) ? text : '/' + text);
  }

  function validBase(text) {
    if (!/^https?:\/\/[^/]/i.test(text) || /[\s\\?#{}]/.test(text)) return false;
    try {
      const url = new URL(text);
      return !url.username && !url.password;
    } catch {
      return false;
    }
  }

  function activeBase() {
    const name = $('environment').value;
    const base = environments.find(env => env.name === name)?.variables?.base_url;
    return Object.hasOwn(temporary, 'base_url') || !base || !validBase(base) ? '' : base;
  }

  function joined(base, path) {
    return (path.startsWith('/') ? base.replace(/\/+$/, '') : base) + path;
  }

  function refresh() {
    if (current?.mode === 'document') design.address();
    const full = fullUrl(), name = $('environment').value, base = activeBase();
    const label = full ? '完整 URL' : Object.hasOwn(temporary, 'base_url') ? '临时前置 URL'
      : base || '设置前置 URL';
    $('address-prefix').textContent = label;
    prefix.classList.toggle('literal', !!full);
    prefix.title = `${name || '无环境'} · ${label} · 切换或管理前置 URL`;
    prefix.setAttribute('aria-label', prefix.title);
    preview.hidden = !input.value.trim();
    preview.textContent = full ? '直接使用输入的地址或变量，不拼接环境前缀'
      : base ? `请求地址 · ${joined(base, value().slice(marker.length))}`
      : Object.hasOwn(temporary, 'base_url') ? '使用临时前置 URL，值已隐藏' : '请选择环境或设置前置 URL';
  }

  function render(url) {
    // Only split an exact template boundary. Legacy literals and custom variables round-trip unchanged.
    const split = url.startsWith(marker + '/') || url.startsWith(marker + '?');
    original = split ? '' : url;
    input.value = split ? url.slice(marker.length) : url;
    refresh();
  }

  function applyBase(variables) {
    const field = $('env-base-url');
    const previous = environments.find(env => env.name === $('edit-env').value)?.variables?.base_url;
    if (field.value && Object.hasOwn(variables, 'base_url')) {
      throw new Error('前置 URL 已定义 base_url，请移除重复的环境变量。');
    }
    const base = variables.base_url ?? field.value;
    if (base === previous) {
      variables.base_url = previous;
    } else if (base.trim()) {
      if (!validBase(base.trim())) {
        field.focus();
        throw new Error('前置 URL 需为 HTTP(S) 地址，可带端口和路径，不能含凭据、查询参数或片段。');
      }
      variables.base_url = base.trim();
    }
  }

  input.addEventListener('input', () => {
    if (input.value.startsWith(marker + '/')) render(input.value);
    else refresh();
  });
  function use(text) {
    render(text);
    input.dispatchEvent(new Event('input', {bubbles: true}));
    input.focus();
  }

  function pathOf(text, base) {
    const root = base.replace(/\/+$/, '');
    if (root && text.startsWith(root) && /^[/?]/.test(text.slice(root.length))) return text.slice(root.length);
    return text.replace(/^(?:https?:\/\/[^/?#]+|\{\{[^}]+\}\})(?=[/?]|$)/i, '') || '/';
  }

  options.addEventListener('beforetoggle', event => {
    if (event.newState !== 'open') return;
    const rect = prefix.getBoundingClientRect();
    options.style.left = Math.max(8, Math.min(rect.left, innerWidth - 388)) + 'px';
    options.style.top = rect.bottom + 6 + 'px';
    const full = fullUrl(), base = activeBase(), text = input.value.trim();
    const path = full ? pathOf(text, base) : value().slice(marker.length);
    const canSplit = !full || /^[/?]/.test(path);
    $('address-environments').replaceChildren(...environments.map(env => {
      const url = env.variables.base_url;
      const active = $('environment').value === env.name;
      const item = button('', '', () => {
        options.hidePopover();
        if (!active) {
          $('environment').value = env.name;
          $('environment').dispatchEvent(new Event('change'));
        }
        if (full) use(marker + path);
        else input.focus();
      });
      item.disabled = !canSplit;
      item.append(element('span', 'truncate', env.name), element('code', 'truncate',
        active && Object.hasOwn(temporary, 'base_url') ? '临时覆盖' : url && validBase(url) ? url : '未设置有效地址'));
      if (active && !full) item.append(icon('check'));
      return item;
    }));
    convert.textContent = full ? `使用环境前缀 · ${canSplit ? path : '请先填写路径'}` : '转为完整 URL';
    convert.disabled = full ? !canSplit : !base;
    convert.onclick = () => {
      options.hidePopover();
      use(full ? marker + path : joined(base, path || '/'));
    };
  });
  $('address-manage').onclick = () => {
    options.hidePopover();
    $('open-env').click();
    $($('edit-env').value ? 'env-base-url' : 'env-name').focus();
  };
  function display() {
    const base = activeBase();
    return base && !fullUrl() && value() ? joined(base, value().slice(marker.length)) : value();
  }
  return {value, render, refresh, applyBase, display};
})();
