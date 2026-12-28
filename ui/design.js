// Request views share the live editor draft. Documentation never executes HTML
// or fetches resources referenced by an imported Markdown document.
const design = (() => {
  const page = $('api-page');
  function positionCreationMenu() {
    const menu = $('creation-menu');
    if (!menu?.matches(':popover-open')) return;
    const rect = menu.previousElementSibling.getBoundingClientRect();
    const gap = 8;
    const left = rect.left + (rect.width - menu.offsetWidth) / 2;
    const below = rect.bottom + gap;
    const above = rect.top - gap - menu.offsetHeight;
    const top = below + menu.offsetHeight <= innerHeight - gap || rect.top < innerHeight - rect.bottom ? below : above;
    menu.style.left = `${Math.max(gap, Math.min(left, innerWidth - menu.offsetWidth - gap))}px`;
    menu.style.top = `${Math.max(gap, Math.min(top, innerHeight - menu.offsetHeight - gap))}px`;
  }
  new ResizeObserver(positionCreationMenu).observe(page);
  page.addEventListener('scroll', positionCreationMenu);
  window.addEventListener('resize', positionCreationMenu);
  const kinds = {model:'数据模型',markdown:'Markdown',response:'响应组件',auth:'鉴权组件',template:'默认模板'};
  const examples = {model:'{\n  "id": 1,\n  "name": "示例"\n}',markdown:'# 使用说明\n\n',response:'{\n  "code": 0,\n  "data": {}\n}',auth:'Bearer {{token}}',template:'## 用途\n\n## 调用条件\n\n## 返回说明\n'};
  const row = (...items) => {
    const node = element('div','row design-row');
    node.append(...items); return node;
  };
  const spacer = () => element('div','spacer');
  const code = text => element('pre','design-code',text);
  function markdown(text) {
    const root = element('div','api-rich');
    let block, list;
    for (const line of text.split(/\r?\n/)) {
      if (/^```/.test(line)) {
        if (block) block = null;
        else { block = code(''); root.append(block); }
        list = null;
      } else if (block) block.append(line+'\n');
      else if (/^[-*] /.test(line)) {
        if (!list) { list = element('ul'); root.append(list); }
        list.append(element('li','',line.slice(2)));
      } else {
        list = null;
        const heading = line.match(/^(#{1,4})\s+(.*)/);
        if (heading) root.append(element('h'+(heading[1].length+1),'',heading[2]));
        else if (line.trim()) root.append(element('p','',line));
      }
    }
    return root;
  }
  function address() {
    if ($('doc-url')) $('doc-url').textContent = requestAddress.display() || '尚未填写地址';
    if ($('doc-env')) $('doc-env').textContent = $('environment').value || '无环境';
  }
  function documentPage(d) {
    const title = element('h1','',tabName(current));
    const url = element('code'); url.id = 'doc-url';
    const env = element('strong'); env.id = 'doc-env';
    const route = row(methodLabel(d.method),url,button('复制地址','icon',()=>perform(()=>copy(requestAddress.display())),'copy'));
    route.classList.add('api-route');
    page.append(row(title,button('编辑接口','icon',()=>mode('edit'),'edit'),
      button('预览与导出','icon',()=>perform(()=>previewDocs(false)),'paper'),button('调试','primary',()=>mode('debug'),'bolt')),
      route,row(element('span','','目录'),element('strong','',d.collection || '默认分组'),element('span','','环境'),env,
        element('span','',current.dirty || !current.id ? '未保存' : `已保存 · #${current.id}`)),element('h3','','接口说明'));
    address();
    page.append(d.description ? markdown(d.description) : button('添加接口说明','link',()=>mode('edit','docs'),'add'));
    const notes = new Map(d.parameterDocs.filter(([k])=>k));
    const table = element('table','catalog-table');
    const header = table.createTHead().insertRow();
    for (const label of ['参数名','位置','说明']) header.append(element('th','',label));
    const body = table.createTBody();
    const add = (name,place,note) => {
      const tr = body.insertRow();
      for (const item of [name,place,note]) tr.insertCell().textContent = item || '—';
    };
    for (const [type,fields] of [['query',d.query],['header',d.headers],['field',d.bodyType === 'multipart' ? d.fields : []]]) {
      for (const [key] of fields) if (key) {
        const lookup = notes.has(`${type}.${key}`) ? `${type}.${key}` : key;
        add(key,type,notes.get(lookup)); notes.delete(lookup);
      }
    }
    for (const [key,note] of notes) add(key,'',note);
    if (body.rows.length) page.append(element('h3','','请求参数'),table);
    if (d.body && !['none','binary','multipart'].includes(d.bodyType)) page.append(element('h3','',`请求体 · ${d.bodyType}`),code(d.body));
    page.append(element('h3','','响应示例'));
    if (d.responseExample) page.append(code(d.responseExample));
    else page.append(button('添加示例','link',()=>mode('mock'),'add'));
  }
  function mockPage(d) {
    const input = element('textarea'); input.value = d.responseExample;
    input.placeholder = examples.response; input.spellcheck = false;
    input.setAttribute('aria-label','模拟响应体');
    const output = element('div');
    input.oninput = () => {
      $('docs-example').value = input.value;
      $('docs-example').dispatchEvent(new Event('input',{bubbles:true}));
      output.replaceChildren();
    };
    page.append(row(element('h2','','本地 Mock'),button('保存接口','border',()=>$('save-request').click(),'save'),
      button('模拟响应','primary',()=>{
        if (!input.value.trim()) return notify('请先填写模拟响应体');
        output.replaceChildren(element('h3','','模拟结果 · 未发送网络请求'),pretty(input.value));
      },'bolt')),element('p','','使用响应示例在本地预览返回内容。可从侧栏应用响应组件，随接口一起保存。'),input,output);
  }
  function casesPage() {
    const id = current.id;
    const list = element('div','catalog-body'), foot = element('div');
    const add = button('新建用例','primary',()=>perform(()=>delivery.openCase({kind:'request',request_id:id,name:tabName(current)})),'add');
    add.disabled = !id;
    page.append(row(element('h2','','单接口用例'),button('编辑断言','border',()=>mode('edit','expect')),
      button('黑盒测试','border',()=>automation.open('cases')),add),list,foot);
    if (!id) return list.append(element('p','','保存接口后可以关联用例。当前草稿可直接调试或执行黑盒测试。'));
    const items = [];
    async function load() {
      foot.replaceChildren(element('p','','正在加载…'));
      try {
        const data = await call('case_catalog',{request_id:id,offset:items.length});
        items.push(...data.items);
        automation.renderTable(list,items);
        foot.replaceChildren();
        if (data.more) foot.append(button('加载更多','link',load));
      } catch (error) { foot.replaceChildren(element('p','fail',error.message),button('重试','border',load)); }
    }
    load();
  }
  function createPage() {
    const cards = element('div','creation-cards');
    for (const [name,symbol,action] of [
      ['新建 HTTP 接口','flow',()=>mode('edit','query')],['新建数据模型','box',()=>resource('model')],
      ['新建 Markdown','paper',()=>resource('markdown')],['快捷请求','bolt',()=>mode('debug')]
    ]) {
      const card = button('','',action,symbol);
      card.append(element('span','',name)); cards.append(card);
    }
    const menu = element('div','create-menu');
    menu.popover = 'auto'; menu.id = 'creation-menu';
    menu.ontoggle = positionCreationMenu;
    const more = button('更多功能','',null,'down'); more.popoverTargetElement = menu;
    for (const [name,symbol,action] of [
      ['新建文件夹','folder',()=>$('new-folder').click()],['导入接口','import',()=>$('open-import').click()],
      ['新建响应组件','layers',()=>resource('response')],['新建鉴权组件','gear',()=>resource('auth')],
      ['新建默认模板','paper',()=>resource('template')],['自动化测试','pulse',()=>automation.open()]
    ]) menu.append(button(name,'',()=>{menu.hidePopover();action();},symbol));
    page.append(cards,more,menu);
  }
  function render() {
    const view = current.mode;
    main.dataset.mode = view;
    $('api-modes').hidden = view === 'create';
    for (const tab of $('api-modes').children) tab.setAttribute('aria-pressed',String(tab.dataset.mode === view));
    page.replaceChildren(); page.scrollTop = 0;
    page.hidden = view === 'debug' || view === 'edit';
    if (view === 'document') documentPage(current.draft);
    if (view === 'mock') mockPage(current.draft);
    if (view === 'cases') casesPage();
    if (view === 'create') createPage();
  }
  function mode(view, section) {
    const creating = current.mode === 'create';
    capture(); expandResult(false);
    current.mode = view;
    if (creating) renderTabs();
    if (section) editSection(section);
    else if (view === 'debug' && current.section === 'docs') editSection('query');
    render();
    if (creating) $(view === 'debug' ? 'url' : 'name').focus();
  }
  for (const tab of $('api-modes').children) tab.onclick = () => mode(tab.dataset.mode);
  document.addEventListener('close', e => {
    if (e.target.id === 'delivery-dialog' && current.mode === 'cases') render();
  },true);
  function apply(item, target) {
    if (target === 'markdown' && new TextEncoder().encode(item.content).length > 16384) throw Error('接口说明最多 16 KiB，请缩短文档');
    if (current.uploading || current.saving) throw Error('请等待当前操作完成');
    const draft = capture();
    let section = 'docs';
    if (target === 'auth') {
      const header = draft.headers.find(([name])=>name.trim().toLowerCase() === 'authorization')
        || draft.headers.find(([name,value])=>!name && !value);
      if (header) [header[0],header[1]] = ['Authorization',item.content];
      else draft.headers.push(['Authorization',item.content]);
      section = 'headers';
    } else if (target === 'model') {
      draft.bodyType = 'json'; draft.body = item.content; section = 'body';
    } else if (target === 'template' || target === 'markdown') draft.description = item.content;
    else draft.responseExample = item.content;
    current.mode = 'edit'; current.section = section;
    current.dirty = true; current.revision++;
    expandResult(false); renderTabs(); renderEditor();
    if (narrow.matches) setSidebar(false);
  }
  function resource(kind, item) {
    const {dialog,content,actions} = docsDialog('asset-dialog',(item ? '编辑' : '新建')+kinds[kind]);
    const name = docInput(content,'input','asset-name','名称','请输入名称');
    name.value = item?.name || ''; name.maxLength = 100;
    const captions = {model:'JSON 示例 · 从字段值推断类型',markdown:'Markdown 正文',auth:'Authorization · 仅支持临时变量',response:'响应示例',template:'接口说明模板'};
    const input = docInput(content,'textarea','asset-input',captions[kind],examples[kind]);
    input.maxLength = kind === 'template' ? 16384 : 65536;
    input.value = item?.content || examples[kind];
    const preview = element('div','asset-preview');
    const draw = () => {
      preview.replaceChildren();
      if (['markdown','template'].includes(kind)) preview.append(markdown(input.value));
      else if (kind === 'model') {
        try {
          const data = JSON.parse(input.value);
          const fields = Array.isArray(data) ? data[0] : data;
          const summary = element('div','model-fields');
          const entries = Object.entries(fields || {});
          for (const [key,value] of entries.slice(0,100)) {
            const type = Array.isArray(value) ? 'array' : value === null ? 'null' : typeof value;
            summary.append(row(element('strong','',key),element('code','',type)));
          }
          preview.append(element('h3','',`${Array.isArray(data)?'数组首项':'对象'} · ${entries.length} 个字段`),summary);
        } catch { preview.append(element('p','fail','请检查 JSON 格式')); }
      } else preview.append(pretty(input.value));
    };
    input.oninput = draw; draw();
    content.append(element('p','','仅保存示例数据。应用时复制到当前草稿，保存接口后生效。'),preview);
    const id = item?.id || crypto.randomUUID().replaceAll('-','');
    const data = () => ({id,kind,version:item?.version || 0,name:name.value.trim(),content:input.value});
    if (item) actions.append(button('删除','danger',()=>perform(async()=>{
      if (!await confirmAction('删除此资源？','已复制到接口的内容不受影响。')) return;
      await call('design_delete',{id,version:item.version}); dialog.close(); await reload();
    })));
    actions.append(spacer());
    const use = (title,target) => button(title,'border',()=>perform(async()=>{
      if (name.value.trim() !== item.name || input.value !== item.content) throw Error('请先保存修改');
      if (!await confirmAction('应用到当前接口？',`${title}，将替换草稿中的对应内容。`)) return;
      apply(item,target); dialog.close();
    }));
    if (item) {
      if (kind === 'model') actions.append(use('填入响应示例','response'));
      actions.append(use(({model:'填入请求体',auth:'应用鉴权',response:'填入响应示例'})[kind] || '填入接口说明',kind));
    }
    const save = button('保存','primary',()=>perform(async()=>{
      const saved = await call('design_save',data());
      dialog.close(); expanded.add(kind); await reload(); notify(`已保存「${saved.name}」`);
    },save),'save');
    actions.append(save); dialog.showModal(); name.focus();
  }
  const expanded = new Set(['components']);
  let revision = 0;
  async function reload() {
    const ticket = ++revision;
    const host = $('resources');
    let items;
    try { ({items} = await call('design_list')); }
    catch (e) {
      if (ticket === revision) host.replaceChildren(button('加载资源失败，重试','link',reload,'refresh'));
      return;
    }
    if (ticket !== revision) return;
    function group(kind,title,symbol,children) {
      const tree = element('details'); tree.open = expanded.has(kind);
      tree.ontoggle = () => tree.open ? expanded.add(kind) : expanded.delete(kind);
      const summary = element('summary');
      summary.append(icon('down'),icon(symbol),title,element('small','',String(children.length)));
      tree.append(summary);
      if (kind !== 'components') {
        summary.append(button('新建'+title,'icon',event=>{event.preventDefault();resource(kind);},'add'));
        for (const entry of children) {
          const link = button(entry.name,'item',()=>perform(async()=>{
            const item = await call('design_get',{id:entry.id});
            resource(kind,item);
          }),symbol);
          link.title = entry.name; tree.append(link);
        }
        if (!children.length) tree.append(button('新建'+title,'item',()=>resource(kind),'add'));
      }
      return tree;
    }
    const section = (kind,symbol) => group(kind,kinds[kind],symbol,items.filter(x=>x.kind === kind));
    const components = group('components','组件库','layers',items.filter(x=>!['markdown','model'].includes(x.kind)));
    components.append(section('response','flow'),section('auth','gear'),section('template','paper'));
    host.replaceChildren(section('model','box'),section('markdown','paper'),components);
  }
  return {mode,render,address,reload};
})();
