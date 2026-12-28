// QA workspace. Subviews share the same authenticated local API as the request editor.
window.delivery = (() => {
  const dialog = element('dialog');
  dialog.id = 'delivery-dialog';
  dialog.setAttribute('aria-label', '提测与验收');
  const head = element('div', 'qa-head'),
    title = element('h2'),
    nav = element('div', 'qa-nav'),
    error = element('div', 'qa-error');
  error.hidden = true;
  error.setAttribute('role', 'alert');
  title.append(icon('check'), '提测与验收');
  head.append(
    title,
    button('关闭', 'icon', () => dialog.close(), 'close')
  );
  dialog.append(head, nav, error);
  document.body.append(dialog);
  const views = new Map(),
    editors = new Map();
  let panel, active, reportPoll, reportRevision = 0;
  function stopReportPoll() {
    clearTimeout(reportPoll);
    ++reportRevision;
  }
  dialog.addEventListener('close', () => {
    if (!dialog.open) stopReportPoll();
  });
  function fail(e) {
    error.hidden = false;
    error.textContent = e.message || String(e);
  }
  async function open(key) {
    stopReportPoll();
    if (!dialog.open) dialog.showModal();
    active = key;
    error.hidden = true;
    for (const [id, item] of views) item.tab.setAttribute('aria-pressed', String(key === id));
    const root = element('div', 'qa-panel');
    if (panel) panel.replaceWith(root);
    else dialog.append(root);
    panel = root;
    try {
      await views.get(key).render(root);
    } catch (e) {
      if (panel === root) fail(e);
    }
    return root;
  }
  function register(key, label, render) {
    const tab = button(label, '', () => open(key));
    views.set(key, { tab, render });
    nav.append(tab);
  }
  $('open-delivery').onclick = () => open(active || 'plans');
  $('open-storage').onclick = () => open('outputs');
  $('open-retention').onclick = () => open('retention');
  const statuses = {
    passed: '通过',
    failed: '失败',
    pending: '待人工',
    blocked: '阻塞',
    cancelled: '取消',
    skipped: '跳过',
    unexecuted: '未执行',
    running: '执行中',
    expired: '已过期',
    interrupted: '已中断',
    incomplete: '未完成',
  };
  const kinds = { request: '接口', manual: '手工', scenario: '场景', security: '安全' };
  const row = (...children) => {
    const r = element('div', 'qa-row');
    r.append(...children);
    return r;
  };
  const p = (t) => element('p', '', t),
    label = (t) => element('strong', '', t);
  const pre = (data) =>
    element('pre', 'qa-code', typeof data === 'string' ? data : JSON.stringify(data, null, 2));
  const csv = (s) =>
    s
      .split(/[,，\n]/)
      .map((v) => v.trim())
      .filter(Boolean);
  const nums = (s) =>
    csv(s).map((v) => {
      if (!/^[1-9][0-9]*$/.test(v)) throw Error('请输入以逗号分隔的正整数编号');
      return Number(v);
    });
  function action(t, fn, cls = 'border') {
    const b = button(t, cls, async () => {
      b.disabled = true;
      error.hidden = true;
      try {
        await fn();
      } catch (e) {
        fail(e);
      } finally {
        b.disabled = false;
      }
    });
    return b;
  }
  function input(val = '', placeholder = '', type = 'text') {
    const n = element(type === 'textarea' ? 'textarea' : 'input');
    if (type !== 'textarea') n.type = type;
    n.placeholder = placeholder;
    if (placeholder) n.setAttribute('aria-label', placeholder);
    n.value = val ?? '';
    n.autocomplete = 'off';
    return n;
  }
  function select(opts, val) {
    const n = element('select');
    for (const [id, t] of opts) n.add(new Option(t, id));
    if (val != null) n.value = val;
    return n;
  }
  function field(name, node) {
    const f = element('label', 'qa-field', name);
    node.removeAttribute('aria-label');
    f.append(node);
    return f;
  }
  function check(t, checked = false) {
    const f = element('label', 'qa-check');
    const n = input('', '', 'checkbox');
    n.checked = checked;
    f.append(n, t);
    return { f, n };
  }
  function block(title, ...children) {
    const b = element('section', 'qa-card');
    b.append(element('h3', '', title), ...children);
    return b;
  }
  function details(title, ...children) {
    const d = element('details', 'qa-details');
    d.append(element('summary', '', title), ...children);
    return d;
  }
  const badge = (k) => element('span', 'qa-status qa-' + k, statuses[k] || k);
  const uid = () => crypto.randomUUID();
  let draft,
    dirty = false,
    selectedReport = 0,
    runDefaults = {},
    reportFilter = {};
  const blank = () => ({
    plan: 'plan-' + uid().slice(0, 8),
    name: '',
    version: 0,
    environment: $('environment').value,
    build: '',
    cases: [],
  });
  const contractLabel = (c) => `${c.source} · ${c.version ? 'v' + c.version : '最新版本'}`;
  async function addCases(cases) {
    draft ||= blank();
    const incoming = cases.find((c) => c.contract)?.contract;
    if (incoming) {
      const bindings = [draft.contract, ...draft.cases.map((c) => c.contract), ...cases.map((c) => c.contract)];
      const conflict = bindings.find(
        (c) => c && (c.source !== incoming.source || (c.version && c.version !== incoming.version))
      );
      if (conflict)
        throw Error(
          `无法混用契约「${contractLabel(conflict)}」和「${contractLabel(incoming)}」。请新建计划，或先移除旧契约用例并解除关联。`
        );
    }
    for (const c of cases) {
      const i = draft.cases.findIndex((v) => v.id === c.id);
      if (i < 0) draft.cases.push(c);
      else if (await confirmAction('更新同编号用例？', c.name + ' · 保存新版本后才会生效。'))
        draft.cases[i] = { ...draft.cases[i], ...c };
      else continue;
      if (c.contract) {
        const { source, version } = c.contract;
        draft.contract = { source, version };
      }
    }
    dirty = true;
    await open('plans');
  }
  function edit(kind, callback) {
    editors.set(kind, callback);
  }
  async function loadPlan(plan, version) {
    if (dirty && !(await confirmAction('切换计划？', '当前草稿的修改尚未保存。'))) return;
    draft = plan ? await call('qa_get_plan', { plan, version }) : blank();
    draft.name ??= draft.plan;
    dirty = false;
    await open('plans');
  }
  async function savePlan() {
    if (!draft.name?.trim() || !draft.cases.length) throw Error('请填写计划名称并添加用例');
    const { plan, name, cases, environment, build, contract } = draft;
    const reply = await call('qa_save_plan', {
      plan,
      name,
      cases,
      environment: environment || undefined,
      build: build || undefined,
      contract,
      base_version: draft.version || 0,
    });
    draft.version = reply.version;
    dirty = false;
    notify('已保存版本 v' + reply.version, dialog);
  }
  function keyValues(obj = {}) {
    const container = element('div', 'qa-pairs'),
      items = [];
    function add(k = '', v = '') {
      const kbox = input(k, '变量名'),
        vbox = input(v, '值');
      kbox.setAttribute('aria-label', '变量名');
      vbox.setAttribute('aria-label', '变量值');
      const line = row(
        kbox,
        vbox,
        action(
          '移除',
          () => {
            line.remove();
          },
          'link'
        )
      );
      container.append(line);
      items.push({ line, kbox, vbox });
    }
    for (const [k, v] of Object.entries(obj)) add(k, v);
    container.append(action('+ 数据变量', () => add(), 'link'));
    return {
      container,
      values: () =>
        Object.fromEntries(
          items
            .filter((i) => i.line.isConnected && i.kbox.value.trim())
            .map((i) => [i.kbox.value.trim(), i.vbox.value])
        ),
    };
  }
  function caseForm(root, c = {}) {
    const id = c.id || uid().slice(0, 12),
      name = input(c.name, '用例名称'),
      kind = select(
        [
          ['request', '接口测试'],
          ['manual', '手工检查'],
        ],
        c.kind || 'request'
      );
    const module = input(c.module, '如 订单'),
      owner = input(c.owner),
      priority = select(
        ['P0', 'P1', 'P2', 'P3'].map((v) => [v, v]),
        c.priority || 'P1'
      );
    const tags = input(c.tags?.join(', '), '功能、异常、边界等，逗号分隔'),
      deps = input(c.depends_on?.join(', '), '先执行的用例编号，逗号分隔');
    const smoke = check('冒烟用例', !!c.smoke),
      ready = check('预期已核对', c.confirmed !== false);
    const before = input(c.precondition),
      steps = input(c.instructions, '操作与检查步骤', 'textarea'),
      expected = input(c.expected, '手工项必填', 'textarea');
    const request = select(
      [
        ['', c.request ? '使用用例内置请求' : '请选择已保存的请求'],
        ...requests.map((r) => [r.id, r.method + ' · ' + r.name + ' (#' + r.id + ')']),
      ],
      c.request_id || ''
    );
    const variables = keyValues(c.variables),
      exp = c.expect || c.request?.expect || {},
      status = input(exp.status, '沿用模板', 'number'),
      contains = input(exp.contains, '沿用模板');
    const ms = input(exp.max_ms, '毫秒', 'number');
    const assertions = keyValues(
      Object.fromEntries(Object.entries(exp.json_equals || {}).map(([k, v]) => [k, JSON.stringify(v)]))
    );
    [...assertions.container.querySelectorAll('button.link')].find((b) =>
      b.textContent.includes('数据变量')
    ).textContent = '+ 字段断言';
    const auto = block(
      '自动检查',
      field('请求模板', request),
      row(field('预期状态码', status), field('包含文本', contains), field('耗时上限', ms)),
      variables.container,
      p('字段断言：左侧填 /data/id 这样的字段路径，右侧填值。数字和布尔值自动识别；文本可用双引号保留原样。'),
      assertions.container
    );
    kind.onchange = () => {
      auto.hidden = kind.value !== 'request';
    };
    kind.onchange();
    kind.disabled = !!c.schema;
    async function apply() {
      if (!name.value.trim()) throw Error('请输入用例名称');
      const item = {
        ...c,
        id,
        name: name.value.trim(),
        kind: kind.value,
        module: module.value,
        priority: priority.value,
        owner: owner.value,
        tags: csv(tags.value),
        smoke: smoke.n.checked,
        confirmed: ready.n.checked,
        depends_on: csv(deps.value),
        precondition: before.value,
        instructions: steps.value,
        expected: expected.value,
      };
      if (item.kind === 'request') {
        if (request.value) {
          item.request_id = Number(request.value);
          delete item.request;
        } else if (!item.request) throw Error('请选择请求模板');
        item.variables = variables.values();
        const eq = Object.entries(assertions.values());
        if (status.value || contains.value || ms.value || eq.length) {
          const base = item.request || (await call('get_request', { id: item.request_id })).request;
          item.expect = {
            ...base.expect,
            status: status.value ? Number(status.value) : base.expect?.status,
            contains: contains.value || base.expect?.contains,
            max_ms: ms.value ? Number(ms.value) : base.expect?.max_ms,
            json_equals: {
              ...base.expect?.json_equals,
              ...Object.fromEntries(
                eq.map(([k, v]) => {
                  try {
                    return [k, JSON.parse(v)];
                  } catch {
                    return [k, v];
                  }
                })
              ),
            },
          };
        } else delete item.expect;
      } else if (!expected.value.trim()) throw Error('请填写手工预期');
      const pos = draft.cases.findIndex((v) => v.id === id);
      if (pos === -1) draft.cases.push(item);
      else draft.cases[pos] = item;
      dirty = true;
      await open('plans');
    }
    root.replaceChildren(
      row(
        element('h2', '', c.id ? '编辑用例' : '添加用例'),
        action('返回计划', () => open('plans'))
      ),
      block(
        '用例 · ' + id,
        row(field('类型', kind), field('名称', name), field('模块', module), field('优先级', priority)),
        row(field('标签', tags), field('负责人', owner), field('用例依赖', deps)),
        field('前置条件', before),
        row(field('操作步骤', steps), field('预期结果', expected)),
        row(smoke.f, ready.f)
      ),
      auto,
      row(
        action('加入当前草稿', apply, 'primary'),
        action('取消', () => open('plans'))
      )
    );
    root.scrollTop = 0;
    name.focus();
  }
  function envSelect(value) {
    return select([['', '选择已配置环境'], ...environments.map((e) => [e.name, e.name])], value);
  }
  function bind(box, name) {
    box.oninput = () => {
      draft[name] = box.value;
      dirty = true;
    };
    return field({ name: '计划名称', environment: '测试环境', build: '构建版本' }[name], box);
  }
  async function openCase(item) {
    if (item.plan && (draft?.plan !== item.plan || draft.version !== item.version || dirty)) {
      if (dirty && !await confirmAction('切换到已保存的用例？', '当前计划草稿尚未保存，继续将丢弃修改。')) return;
      draft = await call('qa_get_plan', {plan:item.plan, version:item.version});
      dirty = false;
    }
    draft ||= blank();
    const data = item.plan ? draft.cases.find(c => c.id === item.id) : item;
    if (!data) throw Error('用例已变更，请刷新列表。');
    if (editors.has(data.kind)) editors.get(data.kind)(structuredClone(data), await open('scenarios'));
    else caseForm(await open('plans'), data);
  }
  function runSuite(item) {
    runDefaults = item ? {plan:item.plan,version:item.version,environment:item.environment || $('environment').value,build:item.build || ''} : {};
    return open('run');
  }
  function report(id) {
    selectedReport = id;
    return open('reports');
  }
  async function plans(root) {
    draft ||= blank();
    const available = (await call('qa_list_plans')).plans;
    const list = select(
      [['', '选择计划'], ...available.map((x) => [x.key, (x.name || x.key) + ' · v' + x.version])],
      draft.plan
    );
    const versions = draft.version ? (await call('qa_list_plans', { plan: draft.plan })).plans : [];
    const history = select(
      versions.map((x) => [x.version, 'v' + x.version + ' · ' + new Date(x.created_ms).toLocaleDateString()]),
      draft.version
    );
    list.setAttribute('aria-label', '选择计划');
    history.setAttribute('aria-label', '选择已保存的版本');
    list.onchange = () => perform(() => loadPlan(list.value));
    history.onchange = () => perform(() => loadPlan(draft.plan, Number(history.value)));
    const file = input('', '', 'file');
    file.accept = '.json';
    file.hidden = true;
    file.onchange = () =>
      perform(async () => {
        const f = file.files[0];
        if (!f) return;
        if (f.size > 4 * 1024 * 1024) throw Error('计划文件超过 4 MiB');
        const data = JSON.parse(await f.text());
        const result = await call('qa_import_plan', { data });
        if (
          await confirmAction(
            '导入为新草稿？',
            result.warning + '。' + result.missing.join('；') + '。将替换当前未保存的编辑。'
          )
        ) {
          draft = { ...result.plan, plan: blank().plan, version: 0 };
          dirty = true;
          await open('plans');
        }
      });
    const top = row(
      action('新建计划', () => loadPlan()),
      list,
      action('导入', () => file.click()),
      file
    );
    if (versions.length)
      top.append(
        history,
        action('导出', async () => {
          if (dirty) throw Error('请先保存草稿');
          const args = { plan: draft.plan, version: draft.version };
          const out = await call('qa_export_plan', args);
          const area = details(
            '核对脱敏内容',
            pre(out.data),
            action(
              '保存至用例目录',
              async () => {
                const result = await call('qa_export_plan', { ...args, save: true });
                notify('已保存 ' + result.file.path);
              },
              'primary'
            )
          );
          area.open = true;
          top.after(area);
        })
      );
    top.append(
      element('span', 'spacer'),
      action('保存版本', async () => {
        await savePlan();
        await open('plans');
      }),
      action(
        '预览提测',
        async () => {
          if (dirty || !draft.version) await savePlan();
          runDefaults = {};
          await open('run');
        },
        'primary'
      )
    );
    const fields = row(
      bind(input(draft.name, '如：订单回归'), 'name'),
      bind(envSelect(draft.environment), 'environment'),
      bind(input(draft.build, '如：2026.12.26'), 'build')
    );
    if (draft.contract)
      fields.append(
        row(
          p('契约文档：' + draft.contract.source + ' · v' + draft.contract.version),
          action(
            '解除关联',
            () => {
              delete draft.contract;
              dirty = true;
              return open('plans');
            },
            'link'
          )
        )
      );
    const search = input('', '搜索模块、标签、优先级、编号、请求或名称');
    search.type = 'search';
    const table = element('div', 'qa-table');
    function draw() {
      table.replaceChildren();
      const filter = search.value.toLowerCase();
      for (const [i, c] of draft.cases.entries()) {
        const desc = [
          c.module,
          c.priority,
          c.smoke ? '冒烟' : '',
          ...(c.tags || []),
          c.request_id ? '请求 #' + c.request_id : '',
          c.owner,
        ]
          .filter(Boolean)
          .join(' · ');
        if (![c.id, c.name, c.request?.name, desc, kinds[c.kind]].join(' ').toLowerCase().includes(filter))
          continue;
        const info = element('div', 'qa-grow');
        info.append(label(c.name), p(c.id + ' · ' + desc));
        const editCase = async () => {
          if (editors.has(c.kind)) editors.get(c.kind)(structuredClone(c), await open('scenarios'));
          else caseForm(root, c);
        };
        const ops = row(
          action('编辑', editCase, 'link'),
          action(
            '复制',
            () => addCases([{ ...structuredClone(c), id: uid().slice(0, 12), name: c.name + ' 副本' }]),
            'link'
          ),
          action(
            '移除',
            async () => {
              draft.cases.splice(i, 1);
              dirty = true;
              draw();
            },
            'danger'
          )
        );
        if (i)
          ops.prepend(
            action(
              '上移',
              () => {
                draft.cases.splice(i - 1, 0, ...draft.cases.splice(i, 1));
                dirty = true;
                draw();
              },
              'link'
            )
          );
        const line = row(element('small', 'qa-type', kinds[c.kind]), info, ops);
        if (c.confirmed === false) line.prepend(badge('pending'));
        table.append(line);
      }
      if (!table.childElementCount)
        table.append(
          p(draft.cases.length ? '没有匹配的用例' : '从已保存请求或契约添加用例，也可以在此安排人工检查。')
        );
    }
    search.oninput = draw;
    draw();
    const reuse = async () => {
      const from = select(available.map((x) => [x.key, x.name]));
      const entries = element('div', 'qa-table');
      const lookup = async () => {
        const source = await call('qa_get_plan', { plan: from.value });
        entries.replaceChildren();
        for (const item of source.cases)
          entries.append(
            row(
              label(item.name),
              p(item.module || item.id),
              action('添加', () => addCases([item]), 'link')
            )
          );
      };
      from.setAttribute('aria-label', '复用来源');
      from.onchange = () => perform(lookup);
      root.replaceChildren(
        row(
          label('从用例库复用'),
          from,
          action('返回', () => open('plans'))
        ),
        entries
      );
      if (from.value) await lookup();
      else entries.append(p('还没有已保存的计划。'));
    };
    root.append(
      top,
      block('计划信息 · ' + draft.plan + (dirty ? ' · 未保存' : ''), fields),
      block(
        '测试用例 · ' + draft.cases.length,
        row(
          action('添加用例', () => caseForm(root), 'primary'),
          action('复用用例', reuse),
          action('契约生成', () => open('contracts')),
          action('添加场景或权限检查', () => open('scenarios'))
        ),
        search,
        table
      )
    );
  }

  async function runPanel(root) {
    const options = (await call('qa_list_plans')).plans;
    const plan = select(
      [['', '单接口或契约'], ...options.map((x) => [x.key, x.name])],
      runDefaults.plan ?? draft?.plan ?? ''
    );
    const ver = select([]),
      env = envSelect(runDefaults.environment ?? draft?.environment ?? $('environment').value),
      build = input(runDefaults.build ?? draft?.build, '输入提测版本');
    const req = select(
      [['', '按契约用例'], ...requests.map((r) => [r.id, r.name + ' (#' + r.id + ')'])],
      runDefaults.request_id || ''
    );
    const scope = select(
      [
        ['all', '全量'],
        ['smoke', '冒烟'],
        ['changed', '本次变更'],
        ['failed', '失败复测'],
      ],
      runDefaults.scope || 'all'
    );
    const changed = input('', '接口编号，逗号分隔'),
      base = input(runDefaults.baseline, '历史报告编号', 'number'),
      related = input('', '压测、黑盒或覆盖率报告编号，逗号分隔');
    const contracts = (await call('contract_list')).revisions;
    const contract = select([
      ['', '沿用计划或不关联'],
      ...contracts.map((s) => [s.key, contractLabel({ source: s.key, version: s.version })]),
    ]);
    const context = runContext();
    const temporaryNames = Object.keys(context.variables || {});
    const temporary = check('使用请求编辑器本次临时变量：' + temporaryNames.join('、'));
    const security = check('包含已授权的安全回归'),
      docs = check('保存接口文档', true),
      reports = check('保存测试报告', true);
    const box = element('div'),
      header = block(
        '选择提测范围',
        row(field('计划', plan), field('版本', ver), field('请求', req), field('契约来源', contract)),
        row(field('环境', env), field('构建版本', build), field('范围', scope), field('基线报告', base)),
        row(field('变更接口', changed), field('关联结果', related)),
        row(security.f, docs.f, reports.f)
      );
    function resetTemporary() {
      temporary.n.checked = false;
      temporary.n.disabled = !context.environment || env.value !== context.environment;
    }
    if (temporaryNames.length) header.append(temporary.f);
    env.onchange = resetTemporary;
    ver.onchange = resetTemporary;
    async function selectPlan(initial = false) {
      req.disabled = !!plan.value;
      ver.disabled = !plan.value;
      ver.replaceChildren();
      if (plan.value) {
        const all = (await call('qa_list_plans', { plan: plan.value })).plans;
        for (const record of all) ver.add(new Option('v' + record.version, record.version));
        if (initial && runDefaults.version) ver.value = runDefaults.version;
        else if (initial && draft?.plan === plan.value && draft.version) ver.value = draft.version;
        if (!initial) {
          const item = await call('qa_get_plan', { plan: plan.value });
          env.value = item.environment || env.value;
          build.value = item.build || build.value;
        }
      }
      resetTemporary();
    }
    await selectPlan(true);
    plan.onchange = () => perform(() => selectPlan());
    scope.onchange = () => {
      changed.disabled = scope.value !== 'changed';
    };
    scope.onchange();
    header.oninput = () => box.replaceChildren();
    const preview = action(
      '预览范围与保存位置',
      async () => {
        box.replaceChildren();
        if (!env.value || !build.value.trim()) throw Error('请先选择已配置的测试环境并填写构建版本');
        const args = {
          environment: env.value,
          build: build.value.trim(),
          execution: uid(),
          scope: scope.value,
          security: security.n.checked,
          documents: docs.n.checked,
          reports: reports.n.checked,
          variables: temporary.n.checked && env.value === context.environment ? { ...context.variables } : {},
        };
        if (plan.value) {
          args.plan = plan.value;
          args.version = Number(ver.value);
        } else if (req.value) args.request_id = Number(req.value);
        if (contract.value) {
          const selected = contracts.find((s) => s.key === contract.value);
          args.contract = { source: selected.key, version: selected.version };
        }
        if (base.value) args.baseline = Number(base.value);
        if (!changed.disabled) args.changed = nums(changed.value);
        args.related = nums(related.value);
        const data = await call('qa_preview', args);
        const panel = block(
          '执行前确认 · ' + data.planned + ' 项 / 最多 ' + data.requests + ' 次请求',
          p('环境：' + args.environment + ' · 版本：' + args.build),
          p('报告：' + data.paths.reports + '　文档：' + data.paths.docs)
        );
        if (data.contract) panel.append(p('本次契约：' + contractLabel(data.contract)));
        for (const s of data.selection) {
          panel.append(
            row(
              label(s.name),
              p(s.reason + ' · ' + (s.details.targets || []).join(', ')),
              s.details.writes?.length ? badge('写操作') : element('span')
            )
          );
          if (s.details.steps) panel.append(details('步骤、依赖与收尾', pre(s.details.steps)));
          if (s.details.rules)
            panel.append(
              p(
                '最多 ' +
                  s.details.count +
                  ' 次 · 并发 ' +
                  s.details.concurrency +
                  ' · 每秒 ' +
                  s.details.rate +
                  ' 次 · 限时 ' +
                  s.details.seconds +
                  ' 秒'
              ),
              details('角色、样例与预期', pre(s.details.rules))
            );
        }
        if (data.blocked.length) panel.append(label('将阻塞'), pre(data.blocked));
        if (data.uncovered.length) panel.append(label('未覆盖'), pre(data.uncovered));
        const allow = check('允许以上写操作（已发出的请求不会回滚）');
        if (data.writes.length) panel.append(pre(data.writes), allow.f);
        const start = action(
          '按预览执行',
          async () => {
            if (data.writes.length && !allow.n.checked) throw Error('请先核对并允许列出的写操作');
            const result = await call('qa_run', {
              ...args,
              confirm: data.confirm,
              allow_writes: allow.n.checked,
            });
            selectedReport = result.report_id;
            await open('reports');
          },
          'primary'
        );
        start.disabled = !data.can_run;
        panel.append(start);
        box.append(panel);
        panel.scrollIntoView({ block: 'nearest' });
      },
      'primary'
    );
    root.append(header, preview, box);
  }
  async function record(root, id, offset = 0, status = '', baseline) {
    if (!root.isConnected || !dialog.open || selectedReport !== id) return;
    // Only the latest page or filter may redraw this report and schedule another poll.
    stopReportPoll();
    const revision = reportRevision;
    const current = () => revision === reportRevision && dialog.open && root.isConnected;
    let d;
    try {
      d = await call('qa_report', { report_id: id, offset, status, baseline, limit: 15 });
    } catch (e) {
      if (current()) throw e;
      return;
    }
    if (!current()) return;
    const rerender = () => current() && record(root, id, offset, status, baseline);
    const back = action('‹ 报告列表', () => {
      selectedReport = 0;
      return open('reports');
    });
    const title = row(
      back,
      element('h2', '', `#${id}　${d.plan_name || d.plan || d.execution}`),
      badge(d.state)
    );
    root.replaceChildren(title);
    if (d.state === 'expired') {
      root.append(p('证据已过期，执行编号保留以防止重复发送。'));
      return;
    }
    const counters = element('div', 'qa-stats');
    for (const k of ['passed', 'failed', 'pending', 'blocked', 'skipped', 'cancelled', 'unexecuted']) {
      counters.append(
        action(
          `${statuses[k]}  ${d.counts[k] || 0}`,
          () => record(root, id, 0, k === status ? '' : k, baseline),
          k === status ? 'primary' : 'border'
        )
      );
    }
    root.append(
      p(
        [
          d.environment,
          d.build,
          d.version ? '计划 v' + d.version : '',
          new Date(d.created_ms).toLocaleString(),
          `已记录 ${d.completed} / ${d.planned}`,
        ]
          .filter(Boolean)
          .join('　·　')
      ),
      counters
    );
    if (d.error) root.append(pre(d.error));
    if (d.state === 'running') {
      root.append(
        row(
          p('执行中 · 正在同步进度'),
          action(
            '停止后续用例',
            async () => {
              await call('qa_cancel', { report_id: id });
              await rerender();
            },
            'danger'
          )
        )
      );
      reportPoll = setTimeout(() => perform(rerender), 700);
    } else {
      const compare = input(baseline || d.baseline, '报告编号', 'number');
      const controls = row(
        action(
          '仅复测失败项',
          () => {
            runDefaults = {
              plan: d.plan,
              version: d.version,
              request_id: d.request_id,
              environment: d.environment,
              scope: 'failed',
              baseline: id,
              build: '',
            };
            return open('run');
          },
          'primary'
        ),
        action(d.pinned ? '取消保留' : '固定保留', async () => {
          await call('qa_pin', { report_id: id, pinned: !d.pinned });
          await rerender();
        }),
        field('对比基线', compare),
        action('对比', () => record(root, id, 0, '', Number(compare.value) || undefined))
      );
      controls.firstChild.disabled = !d.counts.failed;
      root.append(controls);
      if (d.comparison) {
        const diff = block(
          '与 #' + d.comparison.baseline + ' 的差异 · ' + (d.comparison.build || '证据已过期')
        );
        if (d.comparison.scope_changed)
          diff.append(p(`执行范围有变化：${d.comparison.scope} → ${d.scope}，请核对增减项。`));
        for (const c of d.comparison.changes || []) {
          for (const item of [c, ...(c.rules || [])]) {
            const transition = `${statuses[item.before] || '—'} → ${statuses[item.after] || '—'}`;
            diff.append(
              row(
                label((item === c ? '' : '规则 · ') + item.id),
                p([item.change, transition, item.reason].filter(Boolean).join(' · '))
              )
            );
          }
        }
        root.append(diff);
      }
      const fileBox = block(
        '交付文件' +
          (d.export_stale ? ' · 人工记录已更新，请重新导出' : d.delivery_complete ? '' : ' · 交付不完整')
      );
      async function save(formats, shown) {
        const args = { report_id: id, formats };
        const preview = shown || (await call('qa_export', { ...args, preview: true }));
        if (
          preview.changed &&
          !(await confirmAction('保存位置已变更', Object.values(preview.paths).join(' · ')))
        )
          return;
        await call('qa_export', { ...args, confirm: preview.confirm });
        await rerender();
      }
      for (const f of d.files || []) {
        const dir = f.path.slice(0, Math.max(f.path.lastIndexOf('/'), f.path.lastIndexOf('\\')));
        fileBox.append(
          row(
            p(f.path),
            action('打开目录', () => call('output_open', { directory: dir }), 'link')
          )
        );
      }
      for (const e of d.export_errors || [])
        fileBox.append(
          row(
            element('span', 'fail', e.format + ' · ' + e.error),
            action('仅重试保存', () => save([e.format]))
          )
        );
      fileBox.append(
        row(
          action('导出 Markdown 与 JSON', () => save(['md', 'json'])),
          action('导出证据包', async () => {
            const content = await call('qa_export', { report_id: id, formats: ['evidence'], preview: true });
            const box = details(
              '脱敏证据包预览',
              pre(content.evidence),
              action('确认保存证据包', () => save(['evidence'], content), 'primary')
            );
            box.open = true;
            fileBox.append(box);
          }),
          action('预览报告', async () => {
            const result = await call('qa_report', {
              report_id: id,
              offset,
              status,
              baseline,
              limit: 15,
              markdown: true,
            });
            fileBox.append(pre(result.markdown));
          })
        )
      );
      root.append(fileBox);
    }
    if (d.related?.length) root.append(details('关联的独立测试结果', pre(d.related)));
    if (d.uncovered?.length) root.append(details('未覆盖项', pre(d.uncovered)));
    if (!d.results.length) root.append(p('当前范围没有已记录的用例。'));
    for (const c of d.results) {
      const line = row(
        badge(c.status),
        label(c.name),
        p([c.id, kinds[c.kind], c.run_id ? '运行 #' + c.run_id : '', c.endpoint].filter(Boolean).join(' · '))
      );
      const content = element('div', 'qa-evidence');
      if (c.reason) content.append(p(String(c.reason)));
      if (c.history_available === false || c.steps?.some((s) => s.history_available === false))
        content.append(p('普通请求历史已清理，本次归档证据仍可查阅。'));
      for (const key of ['precondition', 'instructions', 'expected', 'suggestion', 'limitation'])
        if (c[key]) content.append(p(c[key]));
      for (const chk of c.checks || []) {
        const l = row(
          badge(chk.passed ? 'passed' : 'failed'),
          label(chk.label || chk.rule || '检查'),
          p(`${chk.path || ''}　预期 ${JSON.stringify(chk.expected)} · 实际 ${JSON.stringify(chk.actual)}`)
        );
        content.append(l);
        if (chk.remedy) content.append(p([chk.priority, chk.remedy].filter(Boolean).join(' · ')));
      }
      if (c.steps?.length) content.append(details('各步结果', pre(c.steps)));
      content.append(details('脱敏证据与历史记录', pre(c)));
      if (c.review)
        content.append(p('最近复核：' + c.review.by + ' · ' + c.review.comment + ' · ' + c.review.defect));
      if (!['running', 'interrupted', 'cancelled'].includes(d.state)) {
        const who = input('', '执行人'),
          comment = input('', '已脱敏的实际结果', 'textarea'),
          defect = input(c.review?.defect, '缺陷编号或链接'),
          evidence = input('', '补充证据（请先脱敏）');
        const manual = c.kind === 'manual' && c.manual_ready;
        const verdict = select([
          ['', '请选择人工结论'],
          ...['passed', 'failed', 'blocked', 'skipped'].map((k) => [k, statuses[k]]),
        ]);
        const reviews = details(
          manual ? '人工验收' : '关联缺陷与补充记录',
          row(field('记录人', who), field('缺陷', defect)),
          field('实际结果', comment),
          field('证据', evidence)
        );
        if (manual) reviews.append(field('人工结论', verdict));
        reviews.append(
          action(
            '保存复核',
            async () => {
              if (manual && !verdict.value) throw Error('请选择人工结论');
              await call('qa_review', {
                report_id: id,
                case_id: c.id,
                by: who.value,
                comment: comment.value,
                defect: defect.value,
                evidence: evidence.value,
                verdict: manual ? verdict.value : undefined,
              });
              await rerender();
            },
            'primary'
          )
        );
        content.append(
          reviews,
          action(
            '复制缺陷草稿',
            () =>
              copy(
                [
                  `[${d.build}] ${c.name}`,
                  `环境：${d.environment} · 报告 #${id} · 用例 ${c.id}`,
                  c.precondition,
                  c.instructions,
                  c.expected,
                  c.reason,
                  JSON.stringify(c.checks?.filter((x) => !x.passed)),
                  c.review?.comment,
                  c.suggestion,
                ]
                  .filter(Boolean)
                  .join('\n')
              ),
            'link'
          )
        );
      }
      const group = details('', content);
      group.firstChild.append(line);
      group.open = c.status === 'failed' || c.status === 'pending';
      root.append(group);
    }
    const pages = row();
    if (offset)
      pages.append(action('上一页', () => record(root, id, Math.max(0, offset - 15), status, baseline)));
    if (d.next_offset) pages.append(action('下一页', () => record(root, id, d.next_offset, status, baseline)));
    root.append(pages);
  }
  async function reportsPanel(root) {
    if (selectedReport) return record(root, selectedReport);
    const fields = {};
    const filters = row();
    for (const [key, t] of Object.entries({
      build: '构建版本',
      environment: '环境',
      plan: '计划编号',
      case_id: '用例编号',
      endpoint: '接口路径',
      since: '开始时间',
      until: '结束时间',
    })) {
      const n = input(reportFilter[key] || '', t, ['since', 'until'].includes(key) ? 'datetime-local' : 'text');
      fields[key] = n;
      filters.append(field(t, n));
    }
    fields.status = select([['', '全部'], ...Object.entries(statuses)], reportFilter.status);
    filters.append(field('结论', fields.status));
    const entries = element('div', 'qa-table');
    async function load(before) {
      reportFilter = Object.fromEntries(
        Object.entries(fields)
          .filter(([, n]) => n.value)
          .map(([k, n]) => [k, n.value])
      );
      const args = { ...reportFilter, before };
      for (const k of ['since', 'until']) if (args[k]) args[k] = Date.parse(args[k]);
      const result = await call('qa_list', args);
      if (!before) entries.replaceChildren();
      for (const item of result.reports) {
        const n = action(
          '',
          () => {
            selectedReport = item.report_id;
            return open('reports');
          },
          'qa-entry'
        );
        n.append(
          badge(item.state),
          label((item.pinned ? '★ ' : '') + '#' + item.report_id + ' · ' + (item.plan || item.execution)),
          p([item.environment, item.build, new Date(item.created_ms).toLocaleString()].join(' · '))
        );
        entries.append(n);
      }
      if (!entries.childElementCount) entries.append(p('还没有符合条件的提测记录。'));
      if (result.next_before) {
        const more = action('加载更多', async () => {
          more.remove();
          await load(result.next_before);
        });
        entries.append(more);
      }
    }
    root.append(
      details(
        '按版本、时间或用例筛选',
        filters,
        action('筛选', () => load(), 'primary')
      ),
      row(
        element('h2', '', '执行记录'),
        action('刷新', () => load())
      ),
      entries
    );
    await load();
  }
  async function retention(root) {
    const info = await call('qa_retention');
    const { policy } = info;
    const days = input(policy.days, '', 'number'),
      mib = input(policy.mib, '', 'number'),
      mask = input(policy.mask.join(', '), '例如：customerName, number');
    root.append(
      block(
        '证据留存',
        p(`当前使用 ${(info.bytes / 1048576).toFixed(2)} MiB · 保留的关键批次不参与清理。`),
        row(field('保留天数', days), field('容量上限 (MiB)', mib)),
        field('额外遮盖字段，逗号分隔', mask),
        p('保存后，新证据使用以上规则。达到容量限制将暂停新提测，清理需核对批次后手动确认。'),
        action(
          '保存规则并预览',
          async () => {
            await call('qa_retention', {
              save: true,
              policy: { days: Number(days.value), mib: Number(mib.value), mask: csv(mask.value) },
            });
            await open('retention');
          },
          'primary'
        )
      )
    );
    if (info.expired.length)
      root.append(
        block(
          '可清理的提测证据',
          p(`批次：${info.expired.join(', ')} · 可回收 ${(info.reclaimable / 1048576).toFixed(2)} MiB`),
          action(
            '清理所列证据',
            async () => {
              if (
                await confirmAction(
                  '确定清理以上批次的证据？',
                  '此操作无法撤销。已导出的文件和普通请求历史将保留。'
                )
              ) {
                await call('qa_retention', { cleanup: info.confirm });
                await open('retention');
              }
            },
            'danger'
          )
        )
      );
  }
  register('plans', '测试计划', plans);
  register('run', '发起提测', runPanel);
  register('reports', '结果与复测', reportsPanel);
  register('retention', '证据留存', retention);
  return { call, register, edit, addCases, notify, statuses, openCase, loadPlan, runSuite, report, open };
})();
