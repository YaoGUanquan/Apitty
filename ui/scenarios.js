(() => {
  const api = window.delivery;
  const field = (parent, label, initial = '', choices = null, hint = '') => {
    const box = element('label', 'sc-field');
    const input = element(choices ? 'select' : 'input');
    if (choices) {
      for (const [value, text] of choices) input.add(new Option(text, value));
    } else input.placeholder = hint;
    input.value = initial ?? '';
    box.append(element('span', '', label), input);
    parent.append(box);
    return input;
  };
  const row = parent => {
    const item = element('div', 'sc-row');
    parent.append(item);
    return item;
  };
  const action = (title, fn, style = 'border') => {
    const control = button(title, style, () => perform(fn, control));
    return control;
  };
  const split = input => input.value.split(/[，,\n]/).map(s => s.trim()).filter(Boolean);
  const list = (parent, label, values, hint) => field(parent, label, (values || []).join(', '), null, hint);
  const val = input => input.value.trim();
  const selected = el => Array.from(el.children, child => child.read());
  const line = (parent, title, css = 'sc-card') => {
    const item = element('div', css);
    const top = row(item);
    top.append(element('strong', '', title), button('移除', 'link', () => item.remove()));
    parent.append(item);
    return item;
  };
  const binding = (host, data = {}) => {
    const item = line(host, '取值', 'sc-binding');
    const r = row(item);
    const from = field(r, '来源步骤', data.from, null, 'create');
    const pointer = field(r, '响应指针', data.pointer || '/data/id');
    const type = field(r, '类型', data.type || 'integer', [['integer', '整数'], ['number', '数值'], ['boolean', '布尔'], ['string', '字符串']]);
    const target = field(r, '传给', data.target || 'path', [['path', '路径段'], ['query', '查询参数'], ['body', 'JSON 请求体']]);
    const key = field(r, '参数名 / 目标指针', data.key || 'id');
    item.read = () => ({from: val(from), pointer: val(pointer), type: type.value, target: target.value, key: val(key)});
  };
  const requestPicker = (parent, requests, value) => {
    const id = field(parent, '已保存请求 ID', value || '', null, '输入编号或选择');
    id.setAttribute('list', requests.id);
    id.inputMode = 'numeric';
    return id;
  };
  const step = (host, requests, data = {}) => {
    const item = line(host, '请求步骤');
    const r = row(item);
    const id = field(r, '步骤 ID', data.id || `s${host.children.length}`);
    const phase = field(r, '阶段', data.phase || 'step', [['step', '普通'], ['setup', '前置'], ['cleanup', '明确收尾']]);
    const request = requestPicker(r, requests, data.request_id);
    const deps = list(r, '依赖步骤', data.depends_on, '可留空，多个用逗号隔开');
    const bindings = element('div');
    for (const b of data.bindings || []) binding(bindings, b);
    const move = row(item);
    move.append(button('＋ 绑定上一步返回值', 'link', () => binding(bindings)),
      button('上移', 'border', () => { if (item.previousElementSibling) host.insertBefore(item, item.previousElementSibling); }),
      button('下移', 'border', () => { if (item.nextElementSibling) host.insertBefore(item.nextElementSibling, item); }));
    item.append(bindings);
    item.read = () => ({id:val(id), phase:phase.value, request_id:Number(val(request)), depends_on:split(deps), bindings:selected(bindings)});
  };
  const matrixRow = (host, requests, data = {}) => {
    const item = line(host, '固定 GET 样例');
    const top = row(item);
    const id = field(top, '规则 ID', data.id || `rule${host.children.length}`);
    const role = field(top, '测试身份 / 租户', data.role || 'public');
    const credential = field(top, '凭据引用后缀', data.credential, null, '例如 QA_A，勿填密钥');
    const sample = field(top, '隔离样例别名', data.sample, null, 'sample1');
    const request = requestPicker(top, requests, data.request_id);
    const policy = row(item);
    const allow = field(policy, '策略', String(data.allow ?? true), [['true', '允许'], ['false', '拒绝']]);
    const status = field(policy, '预期 HTTP', data.status || 200);
    const business = field(policy, '业务判断路径', data.business || '/code');
    const expected = field(policy, '业务预期（JSON 值）', JSON.stringify(data.expected ?? 0), null, '0 或 "OK"');
    const fields = row(item);
    const visible = list(fields, '可见字段（全部叶子）', data.visible || ['/code'], '/code, /data/*/id');
    const forbidden = list(fields, '禁止返回的字段', data.forbidden, '/data/private');
    const internal = list(fields, '内部错误字段名', data.internal_keys, 'trace, stack');
    const headers = list(fields, '必要响应头', data.required_headers, 'X-Content-Type-Options');
    item.read = () => {
      let code;
      try { code = JSON.parse(val(expected)); } catch { throw new Error('请用 JSON 标量填写业务预期值，例如 0、true 或 "OK"。'); }
      return {id:val(id), role:val(role), credential:val(credential) || null, sample:val(sample), request_id:Number(val(request)), allow:allow.value === 'true',
        status:Number(val(status)), business:val(business), expected:code, visible:split(visible), forbidden:split(forbidden), internal_keys:split(internal), required_headers:split(headers)};
    };
  };
  function show(root, data = {}) {
    const host = element('div', 'sc-workspace');
    root.replaceChildren(host);
    const settings = row(host);
    const mode = field(settings, '用例类型', data.kind || 'scenario', [['scenario', '跨接口场景'], ['security', '权限回归']]);
    const env = field(settings, '环境（与计划一致）', data.environment || $('environment').value);
    const origin = field(settings, '指定测试源', data.origin, null, 'https://qa.example.org');
    const envList = element('datalist'), requests = element('datalist');
    envList.id = 'sc-environments'; requests.id = 'sc-requests';
    env.setAttribute('list', envList.id);
    host.append(envList, requests);
    const info = row(host);
    const caseId = field(info, '用例 ID', data.id || crypto.randomUUID().slice(0, 12));
    const title = field(info, '用例名称', data.name || '');
    const metadata = row(host);
    const module = field(metadata, '模块', data.module);
    const priority = field(metadata, '优先级', data.priority || 'P1', ['P0', 'P1', 'P2', 'P3'].map(p => [p,p]));
    const tags = list(metadata, '标签', data.tags, '多个用逗号隔开');
    const deps = list(metadata, '依赖用例 ID', data.depends_on, '多个用逗号隔开');
    const smoke = field(metadata, '冒烟范围', String(data.smoke ?? false), [['false', '不加入'], ['true', '加入']]);
    const content = element('div'), output = element('div', 'sc-output');
    output.setAttribute('aria-live', 'polite');
    host.append(content);
    const controls = row(host);
    host.append(output);
    const flow = element('div'), rules = element('div');
    const aliases = element('div', 'sc-aliases');
    const scopeReview = element('div', 'sc-output');
    scopeReview.setAttribute('aria-live', 'polite');
    const enabled = document.createElement('input'); enabled.type = 'checkbox';
    let review;
    const reset = () => {
      review = null;
      enabled.checked = false;
      enabled.disabled = true;
      output.replaceChildren();
      scopeReview.replaceChildren();
    };
    const invalidate = () => {reset(); aliases.replaceChildren();};
    const print = text => {
      output.replaceChildren(element('p', '', text));
      requestAnimationFrame(() => output.scrollIntoView({block:'nearest'}));
    };
    const render = () => {
      reset();
      content.replaceChildren();
      if (mode.value === 'scenario') {
        content.append(element('p', '', '按顺序引用已保存请求及其断言。路径段写成 {{id}}，请求体目标填写 /data/id。清理仅限本轮前置 POST 返回 201 的单个资源，取消后仍会尝试已选清理。'), flow,
          button('＋ 添加步骤', 'border', () => step(flow, requests)));
      } else {
        const load = action('读取本机矩阵', async () => {
          const current = val(env);
          const scope = await api.call('scenario_scope', {environment:current});
          if (current !== val(env)) return;
          reset(); rules.replaceChildren();
          if (scope.origin) origin.value = scope.origin;
          for (const rule of scope.rules) matrixRow(rules, requests, rule);
          renderAliases(scope.rules, data.rules);
          if (!scope.rules.length) print('此环境尚未登记。请添加规则并核对后启用。');
        });
        const approve = action('核对固定范围', async () => {
          reset();
          const args = config();
          const result = await api.call('scenario_review', args);
          if (JSON.stringify(args) !== JSON.stringify(config())) return;
          review = result;
          scopeReview.append(element('p', '', `将登记 ${result.scope.rules.length} 个 GET 样例。请逐项核对目标、身份与资源：`));
          result.scope.targets.forEach((url, i) => {
            const rule = result.scope.rules[i];
            scopeReview.append(element('p', '', `${rule.id} · ${rule.role} · ${rule.sample} · GET ${url}`));
          });
          enabled.disabled = false;
          confirmation.scrollIntoView({block:'center'});
        });
        const grant = action('保存并启用矩阵', async () => {
          if (!review || !enabled.checked) throw new Error('请先核对范围，再勾选确认授权。');
          const result = await api.call('scenario_grant', {...config(), review, authorized:true});
          renderAliases(result.rules);
          reset(); print('授权已保存。勾选本次要验收的规则，在计划执行时另外启用权限回归。');
        });
        const revoke = action('撤销环境授权', async () => {
          await api.call('scenario_revoke', {environment:val(env)});
          reset(); aliases.replaceChildren(); print('已撤销该环境的所有权限规则。');
        });
        content.append(element('p', '', '只读 GET，不能包含请求体和自定义认证头。身份 public 代表公开访问；其他角色仅填本机环境变量 APITTY_TEST_ROLE_ 的后缀。多项用逗号分隔，数组用 /*。'), load, rules);
        row(content).append(button('＋ 新增规则', 'border', () => {invalidate(); matrixRow(rules, requests);}), approve, revoke);
        content.append(scopeReview);
        const confirmation = element('label', 'sc-consent');
        confirmation.append(enabled, '已获授权，允许按核对的范围执行固定样例，替换该环境原有矩阵');
        row(content).append(confirmation, grant);
        content.append(element('h3', '', '本次验收规则'), aliases, element('p', '', '每个用例最多 20 次请求，串行，每秒最多 2 次，总计 30 秒。结果仅覆盖选定的样例。'));
      }
    };
    function renderAliases(items, existing) {
      aliases.replaceChildren();
      for (const rule of items) {
        const box = element('label', 'sc-consent');
        const input = document.createElement('input');
        input.type = 'checkbox'; input.value = rule.id;
        input.checked = !existing || existing.includes(rule.id);
        box.append(input, `${rule.id} · ${rule.role} · ${rule.sample} · ${rule.allow ? '允许' : '拒绝'}`);
        aliases.append(box);
      }
    }
    function config() {return {environment:val(env),origin:val(origin),rules:selected(rules)};}
    function read() {
      const item = {...data, kind:mode.value, id:val(caseId), name:val(title), module:val(module), priority:priority.value, tags:split(tags), depends_on:split(deps), smoke:smoke.value === 'true'};
      if (!item.id || !item.name) throw new Error('请输入用例 ID 和名称。');
      if (mode.value === 'scenario') {
        delete item.rules;
        item.origin = val(origin); item.steps = selected(flow);
      } else {
        delete item.steps; delete item.origin;
        item.rules = Array.from(aliases.querySelectorAll('input:checked'), el => el.value);
        if (!item.rules.length) throw new Error('请先读取或登记本机规则，再选择要验收的规则。');
      }
      return item;
    }
    async function preview() {
      const item = read();
      const report = await api.call('scenario_preview', {environment:val(env), case:item});
      if (report.blocked.length) {print('阻塞：' + report.blocked.join('；'));return null;}
      print(`${report.targets.join('、')} · ${report.count} 个请求 · 写入步骤：${report.writes.join('、') || '无'}`);
      for (const s of report.steps || []) output.append(element('p', '', `${s.id} · ${s.method} #${s.request_id} · ${s.phase === 'cleanup' ? '收尾 · ' : ''}依赖：${s.depends_on.join('、') || '无'}`));
      for (const r of report.rules || []) output.append(element('p', '', `${r.id} · ${r.role} · GET #${r.request_id} · ${r.sample} · 预期 ${r.status}`));
      return item;
    }
    controls.append(action('预览范围', preview), action('加入测试计划', async () => {
      const item = await preview(); if (item) await api.addCases([item]);
    }, 'primary'));
    mode.onchange = render;
    env.oninput = () => {reset();aliases.replaceChildren();rules.replaceChildren();};
    origin.oninput = invalidate;
    rules.oninput = invalidate;
    rules.onclick = e => {if (e.target.closest('button')) invalidate();};
    for (const s of data.steps || [{}]) step(flow, requests, s);
    render();
    Promise.allSettled([api.call('list_environments', {}), api.call('list_requests', {limit:100})]).then(([envs, saved]) => {
      if (envs.status === 'fulfilled') {
        for (const e of envs.value.environments) envList.append(new Option(e.name, e.name));
        if (!env.value && envs.value.environments.length === 1) env.value = envs.value.environments[0].name;
      }
      if (saved.status === 'fulfilled') {
        for (const r of saved.value.requests) requests.append(new Option(`${r.method} · ${r.name}`, String(r.id)));
      }
      if (envs.status === 'rejected' || saved.status === 'rejected') print('部分列表加载失败，可手动输入环境名和已保存请求编号。');
    });
  }
  api.register('scenarios', '场景与权限', root => show(root));
  for (const kind of ['scenario', 'security']) api.edit(kind, (item, root) => show(root, item));
})();
