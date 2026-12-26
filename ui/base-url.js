// The editor displays a path; saved requests, tests and exports still use a single URL template.
const requestAddress = (() => {
  const marker = '{{base_url}}';
  const input = $('url');
  const prefix = $('address-base');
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

  function refresh() {
    prefix.hidden = fullUrl();
    $('address-full').hidden = !prefix.hidden;
    if (prefix.hidden) return;
    const name = $('environment').value;
    const base = environments.find(env => env.name === name)?.variables?.base_url;
    const label = Object.hasOwn(temporary, 'base_url') ? '临时前置 URL'
      : !base ? '设置前置 URL' : validBase(base) ? base : '检查前置 URL';
    $('address-prefix').textContent = label;
    prefix.title = `${name || '无环境'} · ${label} · 点击设置前置 URL`;
    prefix.setAttribute('aria-label', prefix.title);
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
  prefix.onclick = () => {
    $('open-env').click();
    $($('edit-env').value ? 'env-base-url' : 'env-name').focus();
  };
  return {value, render, refresh, applyBase};
})();
