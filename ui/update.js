;(() => {
  const dialog = $('update-dialog'), reminder = $('update-reminder');
  const trigger = $('open-update'), badge = $('update-badge');
  const toolbar = $('toolbar-update'), skip = $('update-skip');
  const checkButton = $('update-check'), installButton = $('update-install');
  const status = $('update-status'), detail = $('update-detail');
  const progress = $('update-progress');
  let current, release, reminded, checking = false, installing = false, downloading = false;
  let checkError = '', installError = '';
  let firstCheck, interval, poll, pollId = 0, closed = false;

  function size(bytes) {
    if (bytes >= 1048576) return `${(bytes / 1048576).toFixed(1)} MiB`;
    return bytes >= 1024 ? `${(bytes / 1024).toFixed(1)} KiB` : `${bytes} B`;
  }

  function render() {
    const available = release?.status === 'available';
    const ready = release?.status === 'ready';
    const installed = release?.status === 'installed';
    const latest = release?.latest;
    const version = current ? `Apitty v${current}` : 'Apitty';
    $('version').textContent = version;
    badge.textContent = installing ? '安装中' : downloading ? '下载中' : installed ? '待重启'
      : installError ? '更新失败' : ready ? '待安装' : available ? '有新版' : '';
    badge.hidden = !badge.textContent;
    badge.className = installError ? 'fail' : '';
    toolbar.classList.toggle('active', available || ready || installed);
    toolbar.title = trigger.title = downloading ? `正在下载 Apitty ${latest}` : installing ? '正在安装'
      : ready ? `Apitty ${latest} 已下载` : available ? `查看新版 v${latest}` : installed ? '更新已安装，重启后生效' : '检查更新';
    toolbar.setAttribute('aria-label', toolbar.title);
    trigger.setAttribute('aria-label', `${version} · ${badge.textContent || trigger.title}`);

    let title = '', message = '';
    if (checking) {
      title = '正在检查更新…';
    } else if (checkError) {
      title = '检查更新失败';
      message = checkError;
    } else if (downloading) {
      title = `正在下载 Apitty ${latest}`;
      message = '可以收起窗口继续工作，校验通过后会提示安装。';
    } else if (installing) {
      title = '正在安装并重启…';
    } else if (installError) {
      title = ready ? '尚未安装' : '下载失败';
      message = installError;
    } else if (installed) {
      title = '更新已安装';
      message = '重启 Apitty 后生效。你可以继续使用当前版本，稍后自行重启。';
    } else if (ready) {
      title = `Apitty ${latest} 已下载`;
      message = '校验已通过。安装后将重新打开工作台，临时变量会清除。请先保存请求并结束正在运行的任务。';
    } else if (available) {
      title = `Apitty ${latest} 可更新`;
      message = release.can_install
        ? '下载将在后台进行，完成后再由你确认安装。'
        : release.reason || '暂无适用于当前平台的更新包，请查看 GitHub Releases。';
    } else if (release?.status === 'empty') {
      title = '暂未发布正式版本';
      message = release.reason || '';
    } else if (release?.status === 'current') {
      title = '已是最新版本';
    }
    status.textContent = title;
    status.className = checking ? 'busy' : checkError || installError ? 'fail' : available || installed ? 'pass' : '';
    const versions = [current ? `当前 v${current}` : ''];
    if (installed && latest) versions.push(`已安装 v${latest}`);
    if (available && release.size > 0) versions.push(`安装包 ${size(release.size)}`);
    $('update-versions').textContent = versions.filter(Boolean).join(' · ');
    detail.textContent = message;
    detail.hidden = !message;
    detail.className = checkError || installError ? 'fail' : '';
    $('update-transfer').hidden = !downloading;
    // Only style headings and bullets. Never interpret release text as HTML.
    const notes = $('update-notes');
    notes.replaceChildren();
    for (const line of (release?.notes || '').split(/\r?\n/)) {
      const heading = line.match(/^#{1,4}\s+(.+)/);
      notes.append(heading ? element('b', '', heading[1]) : line.replace(/^[-*] /, '• ') + '\n');
    }
    $('update-changes').hidden = !release?.notes || checking || !!checkError;
    checkButton.hidden = installing || installed || downloading || ready;
    skip.hidden = !(available || ready) || installing || downloading || checking || !!checkError;
    checkButton.disabled = checking;
    checkButton.textContent = checkError ? '重试检查' : '检查更新';
    installButton.hidden = !(available || ready) || !release.can_install || checking || downloading || installing || !!checkError;
    installButton.textContent = ready ? '安装并重启' : installError ? '重试下载' : '下载';
    $('update-dismiss').textContent = downloading ? '收起' : available || ready ? '稍后' : '关闭';
    for (const control of dialog.querySelectorAll('.dismiss')) control.disabled = installing;
  }

  function remind(text) {
    $('update-reminder-text').textContent = text;
    reminder.hidden = false;
  }

  async function check(manual) {
    if (closed || checking || downloading || installing || ['installed','ready'].includes(release?.status) || (!manual && dialog.open)) return;
    checking = true;
    if (manual) {
      checkError = installError = '';
      render();
    }
    try {
      const result = await call('update_check', {manual});
      const skipped = !manual && !dialog.open && ['available','ready'].includes(result.status)
        && (await call('update_skipped')).skipped === result.latest;
      if (closed) return;
      release = skipped ? undefined : result;
      current = result.current;
      checkError = installError = '';
      reminder.hidden = true;
      if (!skipped && ['available','ready'].includes(result.status) && reminded !== result.latest) {
        reminded = result.latest;
        if (!manual && !dialog.open) {
          remind(`Apitty ${result.latest} ${result.status === 'ready' ? '已下载' : '可更新'}`);
        }
      }
    } catch (error) {
      if (manual || dialog.open) checkError = error.message;
    } finally {
      checking = false;
      if (!closed) render();
    }
  }

  function showProgress({downloaded, total}) {
    const bytes = $('update-bytes');
    if (total > 0) {
      progress.max = total;
      progress.value = downloaded;
      bytes.textContent = downloaded >= total
        ? '下载完成，正在校验…'
        : `${Math.floor(100 * downloaded / total)}% · ${size(downloaded)} / ${size(total)}`;
    } else {
      progress.removeAttribute('value');
      bytes.textContent = downloaded ? `已下载 ${size(downloaded)}` : '正在连接下载服务…';
    }
  }

  function stopPolling() {
    ++pollId;
    clearTimeout(poll);
  }
  function watchProgress() {
    stopPolling();
    const id = pollId;
    async function read() {
      if (id !== pollId || !dialog.open || !downloading) return;
      try {
        const data = await call('update_progress');
        if (id === pollId) showProgress(data);
      } catch {
        // Only the download response determines success or failure.
      }
      if (id === pollId) poll = setTimeout(read, 500);
    }
    poll = setTimeout(read, 300);
  }

  installButton.onclick = async () => {
    if (checking || installing || downloading || !release?.can_install || !release.latest) return;
    if (release.status === 'ready' && pendingWork()) {
      return notify('请先保存或关闭未保存的请求，并等待正在执行的请求完成。');
    }
    installing = release.status === 'ready';
    downloading = !installing;
    installError = '';
    showProgress({downloaded: 0, total: release.size});
    render();
    if (downloading) watchProgress();
    try {
      const result = await call(installing ? 'update_install' : 'update_download', {version: release.latest});
      if (result.status !== (installing ? 'installed' : 'ready')) throw new Error(result.reason || '更新未完成，请重新检查更新。');
      release = result;
      if (installing && result.restarted) window.ipc?.postMessage('finish-update');
    } catch (error) {
      installError = error.message;
    } finally {
      stopPolling();
      installing = downloading = false;
      if (!closed) {
        render();
        if (!dialog.open) {
          remind(installError ? '下载失败，点击查看重试' : `Apitty ${release.latest} 已下载`);
        }
      }
    }
  };

  dialog.oncancel = event => { if (installing) event.preventDefault(); };
  skip.onclick = () => perform(async () => {
    const skipped = release;
    await call('update_skip', {version: skipped.latest});
    if (release === skipped && !downloading && !installing) {
      release = undefined;
      installError = '';
      dialog.close();
      render();
      notify(`已跳过 ${skipped.latest}，仍可手动检查更新`);
    }
  }, skip);
  toolbar.onclick = trigger.onclick = $('update-view').onclick = () => {
    reminder.hidden = true;
    dialog.showModal();
    if (checking || downloading || installing || ['available','ready','installed'].includes(release?.status)) {
      render();
      if (downloading) watchProgress();
    } else check(true);
  };
  $('update-later').onclick = () => { reminder.hidden = true; };
  checkButton.onclick = () => check(true);
  $('update-copy').onclick = () => perform(() => copy($('update-url').textContent));
  dialog.onclose = stopPolling;
  window.addEventListener('pagehide', () => {
    closed = true;
    clearTimeout(firstCheck);
    clearInterval(interval);
    stopPolling();
  }, {once:true});
  document.addEventListener('DOMContentLoaded', () => perform(async () => {
    const info = await call('info');
    if (closed) return;
    current = info.version;
    render();
    if (info.auto_update_check) {
      firstCheck = setTimeout(() => check(false), 3000);
      interval = setInterval(() => check(false), 4 * 60 * 60 * 1000);
    }
  }), {once:true});
})();
