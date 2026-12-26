;(() => {
  const dialog = $('update-dialog'), reminder = $('update-reminder');
  const trigger = $('open-update'), badge = $('update-badge');
  const checkButton = $('update-check'), installButton = $('update-install');
  const status = $('update-status'), detail = $('update-detail');
  const progress = $('update-progress');
  let current, release, reminded, checking = false, installing = false;
  let checkError = '', installError = '';
  let firstCheck, interval, poll, pollId = 0, closed = false;

  function size(bytes) {
    if (bytes >= 1048576) return `${(bytes / 1048576).toFixed(1)} MiB`;
    return bytes >= 1024 ? `${(bytes / 1024).toFixed(1)} KiB` : `${bytes} B`;
  }

  function render() {
    const available = release?.status === 'available';
    const installed = release?.status === 'installed';
    const latest = release?.latest;
    const version = current ? `Apitty v${current}` : 'Apitty';
    $('version').textContent = current ? version : '检查更新';
    badge.textContent = installing ? '更新中' : installed ? '待重启' : installError ? '更新失败' : available ? '有新版' : '';
    badge.hidden = !badge.textContent;
    badge.className = installError ? 'fail' : '';
    trigger.title = available ? `查看新版 v${latest}` : installed ? '更新已安装，重启后生效' : '检查更新';
    trigger.setAttribute('aria-label', `${version} · ${badge.textContent || trigger.title}`);

    let title = '', message = '';
    if (checking) {
      title = '正在检查更新…';
    } else if (checkError) {
      title = '检查更新失败';
      message = checkError;
    } else if (installing) {
      title = '正在更新 Apitty…';
      message = '请保持 Apitty 运行。可以收起此窗口继续工作。';
    } else if (installError) {
      title = '更新失败';
      message = installError;
    } else if (installed) {
      title = '更新已安装';
      message = '重启 Apitty 后生效。你可以继续使用当前版本，稍后自行重启。';
    } else if (available) {
      title = `发现新版本 v${latest}`;
      message = release.can_install
        ? '下载完成后将自动校验并安装，下次启动时生效。'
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
    $('update-transfer').hidden = !installing;
    // A release description is untrusted text, including any embedded HTML or links.
    $('update-notes').textContent = release?.notes || '';
    $('update-changes').hidden = !release?.notes || checking || !!checkError;
    checkButton.hidden = installing || installed;
    checkButton.disabled = checking;
    checkButton.textContent = checkError ? '重试检查' : '检查更新';
    installButton.hidden = !available || !release.can_install || checking || installing || !!checkError;
    installButton.textContent = installError ? '重试更新' : '立即更新';
    $('update-dismiss').textContent = installing ? '收起' : available ? '稍后' : '关闭';
  }

  async function check(manual) {
    if (closed || checking || installing || release?.status === 'installed' || (!manual && dialog.open)) return;
    checking = true;
    if (manual) {
      checkError = installError = '';
      render();
    }
    try {
      const result = await call('update_check', {manual});
      if (closed) return;
      release = result;
      current = result.current;
      checkError = installError = '';
      reminder.hidden = true;
      if (result.status === 'available' && reminded !== result.latest) {
        reminded = result.latest;
        if (!manual && !dialog.open) {
          $('update-reminder-text').textContent = `Apitty v${result.latest} 已发布`;
          reminder.hidden = false;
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
        ? '下载完成，正在校验并安装…'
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
      if (id !== pollId || !dialog.open || !installing) return;
      try {
        const data = await call('update_progress');
        if (id === pollId) showProgress(data);
      } catch {
        // Only the install response determines success or failure.
      }
      if (id === pollId) poll = setTimeout(read, 500);
    }
    poll = setTimeout(read, 300);
  }

  installButton.onclick = async () => {
    if (checking || installing || release?.status !== 'available' || !release.can_install || !release.latest) return;
    installing = true;
    installError = '';
    showProgress({downloaded: 0, total: release.size});
    render();
    watchProgress();
    try {
      const result = await call('update_install', {version: release.latest});
      if (result.status !== 'installed') throw new Error(result.reason || '安装未完成，请重新检查更新。');
      release = result;
    } catch (error) {
      installError = error.message;
    } finally {
      stopPolling();
      installing = false;
      if (!closed) {
        render();
        if (!dialog.open && !document.querySelector('dialog[open]')) {
          notify(installError ? '更新失败，点击底部版本号重试' : '更新已安装，重启 Apitty 后生效');
        }
      }
    }
  };

  trigger.onclick = $('update-view').onclick = () => {
    reminder.hidden = true;
    dialog.showModal();
    if (checking || installing || release?.status === 'available' || release?.status === 'installed') {
      render();
      if (installing) watchProgress();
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
