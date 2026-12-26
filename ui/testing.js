(() => {
  const dialog = $('test-dialog'), output = $('test-results');
  const start = $('test-start'), stop = $('test-stop');
  const labels = {load: '压力测试', cases: '黑盒用例', whitebox:'白盒测试', coverage: '行覆盖率'};
  const commands = {load: '开始压测', cases: '执行用例', whitebox:'运行项目测试', coverage: '检查覆盖率'};
  const running = result => ['running', 'stopping'].includes(result?.phase);
  let active = 'load', timer, selected, busy, view = 0, reportRead = 0;
  let checking = false, stopping = false, readingFile = false, syncError = '';
  const last = {}, errors = {};
  const sample = [
    {name: '正常值', query: {page: '1'}, expect: {status: 200, json_equals: {'/query/page': '1'}}},
    {name: '空值边界', query: {page: ''}, expect: {status: 200, json_equals: {'/query/page': ''}}}
  ];
  $('case-input').value = JSON.stringify([{name: '默认输入', variables: {}}], null, 2);
  $('case-example').onclick = () => { $('case-input').value = JSON.stringify(sample, null, 2); };
  $('cov-file').onchange = () => perform(async () => {
    const file = $('cov-file').files[0];
    if (!file) return;
    $('cov-data').value = '';
    readingFile = true;
    delete last.coverage;
    delete errors.coverage;
    render();
    try {
      if (file.size > 8 * 1024 * 1024) throw new Error('报告最多 8 MiB');
      $('cov-data').value = await file.text();
    } catch (error) {
      errors.coverage = error.message;
      $('cov-file').value = '';
    } finally {
      readingFile = false;
      if (active === 'coverage') render();
      else controls();
    }
  });
  function number(id) {
    const field = $(id);
    if (!field.reportValidity()) throw new Error('请检查数值范围');
    return field.value === '' ? undefined : Number(field.value);
  }
  function settings() {
    const keys = active === 'coverage' ? ['min_coverage'] : ['total', 'concurrency', 'rate'];
    return Object.fromEntries(keys.map(key => [key, number('test-' + key)]));
  }
  function metrics(items) {
    const grid = element('div', 'test-stats');
    for (const [title, value] of Object.entries(items)) {
      const cell = element('div');
      cell.append(element('small', '', title), element('strong', '', String(value)));
      grid.append(cell);
    }
    output.append(grid);
  }
  function controls() {
    const live = active === 'load' && running(last.load);
    start.disabled = !!busy || live || (active === 'load' && checking) || (active === 'coverage' && readingFile)
      || (active === 'whitebox' && !$('test-profile').value);
    $('cov-file').disabled = $('cov-data').disabled = readingFile || busy === 'coverage';
    stop.hidden = !live;
    stop.disabled = !live || stopping || last.load.phase === 'stopping';
  }
  function render(r = last[active]) {
    controls();
    output.replaceChildren();
    selected = running(r) ? null : r;
    $('test-export').hidden = !selected;
    if (busy === active) output.append(element('p', 'busy', `正在${commands[active]}…`));
    if (errors[active]) output.append(element('p', 'fail', errors[active]));
    if (active === 'load' && syncError) output.append(element('p', 'fail', syncError));
    if (!r) return;
    const head = element('div', 'row report-title');
    const flag = {running: '运行中', stopping: '停止中', stopped: '已停止', failed: '任务异常'}[r.phase];
    head.append(element('h3', '', r.title || labels[r.kind] || '压力测试'),
      element('strong', running(r) ? '' : r.passed ? 'pass' : 'fail', flag || (r.passed ? '通过' : '未通过')));
    output.append(head);
    if (r.warning) output.append(element('p', 'fail', r.warning));
    if (r.kind === 'whitebox') {
      const states = {passed:'已完成',failed:'未通过',timed_out:'超时',start_error:'无法启动',runner_error:'执行异常'};
      metrics({状态:states[r.status] || r.status, '耗时 (ms)':r.elapsed_ms, 退出码:r.exit_code ?? '—', 测试项:r.summary ? r.summary.passed + r.summary.failed : '—'});
      if (r.summary) output.append(element('p','',`通过 ${r.summary.passed} · 失败 ${r.summary.failed} · 忽略 ${r.summary.ignored}`));
      if (r.coverage_report_id) output.append(button('查看关联覆盖率报告','link',() => readReport(r.coverage_report_id)));
      else if (r.coverage_status !== 'not_configured') output.append(element('p','fail','未获得本次测试的有效覆盖率数据。'));
    } else if (r.kind === 'coverage') {
      metrics({格式:r.format, 行覆盖率:r.coverage.toFixed(2)+'%', 要求:r.min_coverage+'%', 已执行:`${r.hit} / ${r.total}`});
      if (r.run_id) output.append(element('p', '', `关联请求历史 #${r.run_id}`));
      for (const f of r.files) {
        const row = element('div', 'test-row');
        row.append(element('strong', '', f.path),element('span', '', `${f.hit} / ${f.total}`));
        output.append(row);
        if (f.missing.length) output.append(element('p', 'fail', `未覆盖行：${f.missing.join(', ')}${f.truncated ? ' …' : ''}`));
      }
    } else if (r.kind === 'cases') {
      metrics({执行:r.total, 通过:r.success, 失败:r.failed, 跳过:r.skipped});
      for (const item of r.results) {
        const row = element('div', 'test-row');
        row.append(element('strong', item.passed ? 'pass' : 'fail', item.name),
          element('span', '', `${item.status ?? '错误'} · ${item.elapsed_ms} ms`),
          button(`历史 #${item.run_id}`, 'link', () => perform(async () => {
            await openRun(item.run_id);
            dialog.close();
          })));
        output.append(row);
        if (!item.passed) output.append(element('p', 'fail', item.error || item.failed_checks.join('；')));
      }
    } else {
      const bar = element('progress');
      bar.max = r.planned;
      bar.value = r.total;
      bar.setAttribute('aria-label', '压测完成度');
      output.append(bar);
      metrics({'已完成':`${r.total} / ${r.planned}`, '通过 / 失败':`${r.success} / ${r.failed}`, '吞吐 (次/秒)':r.rps, '耗时 (秒)':(r.elapsed_ms / 1000).toFixed(2),
        '平均 (ms)':r.mean_ms, 'P50 (ms)':r.p50_ms, 'P95 (ms)':r.p95_ms, 'P99 (ms)':r.p99_ms});
      output.append(element('p', '', `并发 ${r.concurrency} · 限速 ${r.rate} 次/秒 · ` +
        Object.entries(r.statuses).map(([code,n]) => `${code} × ${n}`).join('  /  ')));
    }
  }
  async function readReport(id) {
    const currentView = view, read = ++reportRead;
    render(null);
    output.append(element('p', 'busy', '正在读取报告…'));
    try {
      const result = await call('get_report', {id});
      if (view !== currentView || read !== reportRead) return;
      render(result);
      output.scrollIntoView({block:'nearest'});
    } catch (error) {
      if (view === currentView && read === reportRead) output.replaceChildren(element('p', 'fail', error.message));
    }
  }
  async function reportList(currentView) {
    const host = $('test-reports');
    host.replaceChildren(element('p', '', '正在读取报告…'));
    let reports;
    try {
      ({reports} = await call('list_reports'));
    } catch (error) {
      if (view === currentView) host.replaceChildren(element('p', 'fail', error.message));
      return;
    }
    if (view !== currentView) return;
    host.replaceChildren();
    if (!reports.length) host.append(element('p', '', '完成测试后，最近 100 份报告将显示在这里。'));
    for (const r of reports) {
      const row = button('', 'test-row', () => readReport(r.report_id));
      row.append(element('small', '', labels[r.kind]), element('strong', 'truncate', r.title || `#${r.report_id}`),
        element('small', '', new Date(r.timestamp).toLocaleString()), element('span',r.passed?'pass':'fail',r.passed?'通过':'未通过'));
      host.append(row);
    }
  }
  async function profiles(currentView) {
    const select = $('test-profile');
    const previous = select.value;
    select.replaceChildren();
    $('test-profile-note').textContent = '正在读取已登记的测试…';
    let data;
    try {
      data = await call('list_test_profiles');
    } catch (error) {
      if (view === currentView) $('test-profile-note').textContent = error.message;
      return;
    }
    if (view !== currentView) return;
    for (const item of data.profiles) {
      const opt = element('option','',`${item.name} · ${item.timeout_ms / 1000} 秒${item.coverage ? ' · 覆盖率' : ''}`);
      opt.value = item.name;
      opt.selected = item.name === previous;
      select.append(opt);
    }
    $('test-profile-note').textContent = data.profiles.length
      ? '运行本机已登记的项目测试。可在报告中查看执行状态与关联覆盖率。'
      : '还没有已登记的测试。将 APITTY_TEST_PROFILES 指向本地测试配置文件后重启，或在「覆盖率」直接导入已有报告。';
    controls();
  }
  function show(mode) {
    ++view;
    clearTimeout(timer);
    active = mode;
    for (const tab of $('test-nav').children) {
      const on = tab.dataset.test === mode;
      tab.setAttribute('aria-pressed', String(on));
      $('test-' + tab.dataset.test).hidden = !on;
    }
    $('test-target').hidden = !['load','cases'].includes(mode);
    $('save-defaults').hidden = !['load','coverage'].includes(mode);
    start.hidden = mode === 'reports';
    start.textContent = commands[mode] || '';
    if (mode === 'whitebox') profiles(view);
    if (mode === 'reports') reportList(view);
    if (mode === 'load' && busy !== 'load' && !stopping) {
      checking = true;
      if (!running(last.load)) delete last.load;
      syncLoad(view);
    }
    render();
  }
  // Only the visible load tab polls. A stop, a new run or a tab switch invalidates older replies.
  function schedulePoll() {
    clearTimeout(timer);
    if (active !== 'load' || !dialog.open || (!running(last.load) && !syncError)) return;
    const currentView = view;
    timer = setTimeout(() => syncLoad(currentView), syncError ? 2000 : 500);
  }
  async function syncLoad(currentView) {
    try {
      // Another window can replace a completed job. Always read the current job,
      // but send stop with the exact ID displayed when the button was clicked.
      const status = await call('get_load_test');
      if (view !== currentView) return;
      syncError = '';
      if (running(status)) delete errors.load;
      last.load = status.phase === 'idle' || errors.load ? null : status;
    } catch (error) {
      if (view !== currentView) return;
      syncError = `${error.message} 正在重试读取压测状态…`;
    }
    checking = !!syncError;
    render();
    schedulePoll();
  }
  for (const tab of $('test-nav').children) tab.onclick = () => show(tab.dataset.test);
  $('open-tests').onclick = () => perform(async () => {
    const defaults = await call('get_test_settings');
    for (const [key,value] of Object.entries(defaults)) $('test-' + key).value = value;
    $('test-target').replaceChildren(methodLabel($('method').value),
      element('span', 'truncate', $('url').value || '请先在编辑器填写接口地址'),
      element('small','', $('environment').value || '无环境'));
    dialog.showModal();
    show(active);
  }, $('open-tests'));
  dialog.onclose = () => {
    ++view;
    clearTimeout(timer);
  };
  $('save-defaults').onclick = () => perform(async () => {
    await call('save_test_settings',settings());
    notify('已保存测试默认值');
  }, $('save-defaults'));
  start.onclick = () => perform(async () => {
    const mode = active;
    ++view;
    busy = mode;
    delete last[mode];
    delete errors[mode];
    if (mode === 'load') {
      clearTimeout(timer);
      syncError = '';
    }
    render();
    try {
      if (mode === 'whitebox') {
        last.whitebox = await call('run_whitebox',{profile:$('test-profile').value});
      } else if (mode === 'coverage') {
        last.coverage = await call('check_coverage', {...settings(),report:$('cov-data').value,
          name:$('cov-file').files[0]?.name, file_filter:$('cov-filter').value,run_id:number('cov-run')});
      } else {
        const input = {request:requestOfEditor(),...runContext()};
        if (mode === 'load') {
          last.load = await call('start_load_test',{...input,...settings()});
        } else {
          let cases;
          try { cases = JSON.parse($('case-input').value); }
          catch { throw new Error('请检查用例 JSON 格式'); }
          last.cases = await call('run_cases',{...input,cases,stop_on_failure:$('case-stop').checked});
          await perform(refresh);
        }
      }
    } catch (error) {
      errors[mode] = error.message;
    } finally {
      busy = null;
      if (mode === active) {
        if (mode === 'load' && errors.load && dialog.open) {
          checking = true;
          syncLoad(view);
        }
        render();
        if (mode === 'load') schedulePoll();
      } else controls();
    }
  });
  stop.onclick = () => perform(async () => {
    ++view;
    clearTimeout(timer);
    stopping = true;
    controls();
    try {
      last.load = await call('stop_load_test', {job_id:last.load.job_id});
      syncError = '';
    } catch (error) {
      syncError = `${error.message} 正在重试读取压测状态…`;
    } finally {
      stopping = checking = false;
      if (active === 'load') {
        render();
        schedulePoll();
      }
    }
  });
  $('test-export').onclick = () => {
    const link = element('a');
    link.href = URL.createObjectURL(new Blob([JSON.stringify(selected,null,2)],{type:'application/json'}));
    link.download = `apitty-${selected.kind || 'load'}-${selected.report_id || Date.now()}.json`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href),30000);
  };
})();
