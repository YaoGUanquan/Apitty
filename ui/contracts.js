(() => {
  'use strict';
  const {register, call} = window.delivery;
  const states = {
    added:'新增', modified:'有变化', unchanged:'未变化', retired:'已移除', removed:'已移除',
    conflict:'需匹配', retire_candidate:'待核对移除', new:'新用例', not_generated:'本次未生成'
  };
  const rules = {normal:'正常', missing:'缺少必填', null:'空值', empty:'空字符串', minimum:'最小值', maximum:'最大值',
    below_min:'低于下限', above_max:'高于上限', enum:'枚举', outside_enum:'枚举以外', minLength:'最短长度', maxLength:'最长长度', too_short:'过短', too_long:'过长'};
  function node(tag, cls = '', text = '') {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text !== '') el.textContent = text;
    return el;
  }
  function row(...children) {const el = node('div','ct-actions'); el.append(...children); return el;}
  function label(caption, input) {
    const el = node('label', 'ct-field', caption); el.append(input); return el;
  }
  function input(value = '', placeholder = '', type = 'text') {
    const el = node(type === 'textarea' ? 'textarea' : 'input');
    if (type !== 'textarea') el.type = type;
    el.autocomplete = 'off'; el.spellcheck = false; el.value = value ?? ''; el.placeholder = placeholder; return el;
  }
  function check(caption, selected = false) {
    const el = node('label','ct-check'), box = input('', '', 'checkbox');
    box.checked = selected; el.append(box, caption); return [el,box];
  }
  function select(items, current) {
    const el = node('select'); items.forEach(([id, name]) => el.add(new Option(name, id)));
    if (current !== undefined) el.value = current; return el;
  }
  function details(title, ...content) {
    const box = node('details'); box.append(node('summary','',title), ...content); return box;
  }
  function pre(v) {return node('pre','',typeof v === 'string' ? v : JSON.stringify(v,null,2));}
  function parseRows(text) {
    return Object.fromEntries(text.split('\n').filter(s => s.trim()).map(s => {
      const i = s.indexOf('='); if (i <= 0) throw new Error('每一行需填写「字段名=说明或值」。');
      return [s.slice(0,i).trim(),s.slice(i+1).trim()];
    }));
  }
  function lines(dict) {return Object.entries(dict || {}).map(([k,v])=>`${k}=${v}`).join('\n');}
  function diff(item) {
    const area = node('div');
    for (const d of item.diff || []) {
      const line = node('div','ct-row'); line.append(...[d.path,d.before ?? '—',d.after ?? '—'].map(t=>node('span','',t))); area.append(line);
    }
    if (item.affected_cases?.length) area.append(node('p','',`涉及用例：${item.affected_cases.join('、')}`));
    return area;
  }
  register('contracts', '契约文档', async root => {
    const host = node('section','contracts'), bar = node('div','ct-bar'), pane = node('div','ct-stack');
    const status = node('div','ct-status'); status.setAttribute('role','status');
    const source = input('','输入名称创建来源'), revisions = node('select'), operation = node('select');
    const list = node('datalist'); list.id = 'contract-sources'; source.setAttribute('list',list.id);
    const tabs = node('div','ct-actions'); let ops = [], mode = 'sync', active = 0;
    root.replaceChildren(host); host.append(bar, tabs, status, pane);
    function info(message, error = false) {
      status.textContent = message;
      status.classList.toggle('ct-error',error);
      if (error) status.scrollIntoView({block:'nearest'});
    }
    function action(title, fn, cls = 'border') {
      const b = node('button',cls,title); b.type='button';
      b.onclick = async () => {
        b.disabled=true; info('');
        try {await fn();} catch (e) {info(e.message || String(e),true);} finally {b.disabled=false;}
      };
      return b;
    }
    function scope(needVersion=true) {
      const key=source.value.trim(); if (!key) throw new Error('请填写或选择契约来源名称。');
      const args={source:key};
      if (needVersion) {
        if (!revisions.value) throw new Error('请先预览并保存一个契约版本。');
        args.version=Number(revisions.value);
      }
      return args;
    }
    function current() {
      if (!operation.value) throw new Error('请先选择一个已保存的接口。');
      return {...scope(),operation_id:operation.value};
    }
    const sourceList=async()=>{
      const {revisions:all}=await call('contract_list',{});
      list.replaceChildren(...all.map(r=>new Option(`${r.key} · v${r.version}`,r.key)));
      return all;
    };
    async function load(keepVersion = false, target = '', keepSync = false) {
      const ticket=++active, key=source.value.trim(), prev=keepVersion?revisions.value:'';
      const {revisions:versions}=key ? await call('contract_list',{source:key}) : {revisions:[]};
      if (ticket!==active || key!==source.value.trim()) return;
      revisions.replaceChildren(...versions.map(r=>new Option(`v${r.version}`,r.version)));
      if (!versions.length) revisions.add(new Option('新来源',''));
      if (prev) revisions.value=prev;
      const snapshot = revisions.value ? await call('contract_get',scope()) : {operations:[]};
      if (ticket!==active || key!==source.value.trim()) return;
      const previous=target||operation.value;
      ops=snapshot.operations;
      operation.replaceChildren(...ops.map(o=>new Option(`${o.method} ${o.path} · ${o.cases} 条`,o.operation_id)));
      if (ops.some(o=>o.operation_id===previous)) operation.value=previous;
      if (!ops.length) mode='sync';
      render(keepSync && mode==='sync');
    }
    const loadSafe=(keep=false)=>load(keep).catch(e=>info(e.message,true));
    source.oninput=()=>{
      ++active;
      revisions.replaceChildren(); operation.replaceChildren(); ops=[];
      if (mode!=='sync') {mode='sync';render();}
      else {pane.querySelector('.ct-result')?.replaceChildren();render(true);}
    };
    source.onchange=()=>load(false,'',true).catch(e=>info(e.message,true));
    revisions.onchange=()=>loadSafe(true); operation.onchange=()=>render();
    bar.append(label('契约来源',source),list, label('版本',revisions),label('接口',operation),action('刷新',()=>load()),
      action('新建来源',async()=>{source.value='';await load();source.focus();}));
    async function afterSave(res) {
      source.value=res.source; await sourceList(); await load(false,res.operation_id);
      info(`已保存「${res.source}」v${res.version}。`);
    }
    function editor(item, parent) {
      const notes=input(item.notes,'补充用途或业务规则'), codes=input(item.business_codes,'例如 0 成功，10 参数错误'), auth=input(item.auth,'权限、角色与凭据引用');
      const fields=input(lines(item.fields),'query.page=页码\nresponse/data/id=订单编号','textarea');
      const box=node('div','ct-fields');
      box.append(label('人工说明',notes),label('业务码',codes),label('认证要求',auth),label('字段备注 · 每行一项',fields));
      parent.append(box);
      return ()=>{
        const edits={};
        if(notes.value!==(item.notes||''))edits.notes=notes.value;
        if(codes.value!==(item.business_codes||''))edits.business_codes=codes.value;
        if(auth.value!==(item.auth||''))edits.auth=auth.value;
        if(fields.value!==lines(item.fields))edits.fields={...Object.fromEntries(Object.keys(item.fields||{}).map(k=>[k,''])),...parseRows(fields.value)};
        return edits;
      };
    }
    function sync() {
      const box=node('div','ct-card'), output=node('div','ct-result');
      const file=input('','','file'); file.accept='.json,.yaml,.yml';
      const documentText=input('','粘贴 OpenAPI 3.x JSON 或 YAML，或从本地选择文件','textarea');
      const req=input('','已保存的请求编号','number'), runs=input('','示例：12, 13');
      const fields=node('div','ct-fields'); fields.append(label('契约文件',file),label('请求模板 · 可选',req),label('已脱敏运行编号 · 可选',runs));
      let generation = 0;
      file.onchange=async()=>{
        const f=file.files[0];if(!f)return;
        const ticket=++generation;output.replaceChildren();documentText.value='';
        try {if (f.size>2*1024*1024)throw new Error('文档不能超过 2 MiB。');
          const text=await f.text();if(ticket===generation)documentText.value=text;}catch(e){info(e.message,true);}
      };
      for(const field of [documentText,req,runs])field.oninput=()=>{++generation;output.replaceChildren();};
      const preview=action('预览变更',async()=>{
        const inputData=scope(false), ticket=++generation;
        if(documentText.value.trim()) inputData.document=documentText.value;
        if(req.value) inputData.request_id=Number(req.value);
        if(runs.value.trim())inputData.run_ids=runs.value.trim().split(/[,，\s]+/).map(Number);
        if(!inputData.document&&!req.value&&!inputData.run_ids)throw new Error('请选择契约文件、请求模板或运行记录。');
        const result=await call('contract_preview',inputData);
        if(ticket!==generation||source.value.trim()!==inputData.source||!output.isConnected)return;
        output.replaceChildren();
        const picks=[];
        info(`以 v${result.base_version} 为基准，预览 ${result.items.length} 项。${result.warnings.join('；')}`);
        output.append(details('查看预览文档 · 未解决的冲突保持原样',pre(result.draft)));
        for(const item of result.items){
          const panel=node('div','ct-card'), conflict=item.state==='conflict', retire=item.state==='retire_candidate';
          const [toggle,pick]=check(`${item.method} ${item.path} · ${item.summary}`,['added','modified'].includes(item.state));
          panel.append(row(toggle,node('span',conflict||retire?'ct-tag ct-warn':'ct-tag',states[item.state])),diff(item));
          const match=select([['','请选择匹配方式'],['+','另存为新接口'],...(item.candidates||[]).map(id=>[id,`匹配 ${id} ${ops.find(o=>o.operation_id===id)?.path||''}`])]);
          if(conflict)panel.append(label('同名、路径变化或匹配冲突',match));
          if(retire)panel.append(node('p','ct-warn','勾选将从新版本移除该接口与关联用例，旧版本仍保留。'));
          const notes=details('补充人工说明与业务码'); const read=retire?null:editor(item,notes);
          if(!retire)panel.append(notes);
          panel.oninput=e=>{if(e.target!==pick)pick.checked=true;};
          picks.push(()=>{
            if(!pick.checked)return null;
            if(retire)return {index:item.index,retire:true};
            if(conflict&&!match.value)throw new Error(`请选择 ${item.path} 的匹配方式。`);
            return {index:item.index,...read(),...(conflict?match.value==='+'?{create:true}:{target_id:match.value}:{})};
          });output.append(panel);
        }
        output.append(action('采纳选中变更',async()=>{
          const selections=picks.map(fn=>fn()).filter(Boolean);
          if(!selections.length)throw new Error('请勾选需要采纳的变更。');
          await afterSave(await call('contract_apply',{...inputData,base_version:result.base_version,selections}));
        },'primary'));
      },'primary');
      box.append(node('h3','','从契约、已保存请求或运行记录生成文档'),fields,label('OpenAPI 内容',documentText),
        row(preview,node('p','','仅在本地预览，不执行脚本或发送请求。')));pane.append(box,output);
    }
    function docs() {
      const item=ops.find(o=>o.operation_id===operation.value);if(!item)return;
      const box=node('div','ct-card'), output=node('div','ct-result');
      box.append(node('h3','',`${item.method} ${item.path} · ${item.summary}`));const collect=editor(item,box);
      const format=select([['markdown','Markdown'],['openapi','OpenAPI JSON']]);
      const earlier=select(Array.from(revisions.options).filter(o=>o.value!==revisions.value).map(o=>[o.value,o.textContent]));
      const compare=action('对比版本',async()=>{
        const result=await call('contract_diff',{...scope(),base_version:Number(earlier.value)});
        output.replaceChildren(node('h3','',`v${result.base_version} → v${result.version} · ${result.items.length} 处接口变更`));
        for(const item of result.items)output.append(node('strong','',`${states[item.state]} · ${item.method} ${item.path}`),diff(item));
      });compare.disabled=!earlier.value;
      const save=action('保存说明',async()=>{
        const {source,version,operation_id}=current();
        await afterSave(await call('contract_apply',{source,operation_id,base_version:version,selections:[{index:0,...collect(),target_id:operation_id}]}));
      },'primary');
      const view=action('预览整份文档',async()=>{
        const params={...scope(),format:format.value};
        const result=await call('contract_export',params);
        output.replaceChildren(node('p','',result.warnings.join('；')),pre(result.content),action('保存到文档目录',async()=>{
          const saved=await call('contract_export',{...params,save:true});info(`已保存：${saved.file.path}`);
        },'primary'));
      });
      box.append(row(save,action('查看接口定义',async()=>{const data=await call('contract_get',current());output.replaceChildren(pre(data.detail.operation));})),
        row(label('对比基准',earlier),compare,label('格式',format),view));pane.append(box,output);
    }
    function cases() {
      const box=node('div','ct-card'), output=node('div','ct-result');
      const limit=input('30','','number');limit.min='1';limit.max='50';
      const rule=select([['','全部规则'],...Object.entries(rules)]);
      const [onlyLabel,only]=check('只看变化');
      only.onchange=()=>output.querySelectorAll('[data-state]').forEach(x=>x.hidden=only.checked&&x.dataset.state==='unchanged');
      const generate=action('生成候选用例',async()=>{
        const args={...current(),limit:Number(limit.value),rules:rule.value?[rule.value]:[]};
        const data=await call('contract_generate',args);output.replaceChildren();const readers=[];
        info(`${data.changes.length} 项变化。${data.capped?'达到生成上限，请筛选规则。':''}${data.warning}`);
        for(const c of [...data.cases,...data.missing]){
          const panel=node('div','ct-card');panel.dataset.state=c.state;
          const [choose,selected]=check('保存',false),[approved,confirmed]=check('已确认',c.confirmed);
          const name=input(c.name), code=input(c.request.expect.status,'待确认','number'),max=input(c.request.expect.max_ms,'可选','number');
          code.min='100';code.max='599';max.min='1';
          const title=node('div','ct-case'); title.append(choose,label('用例名',name),label('预期 HTTP',code),label('限时 ms',max),approved);
          panel.append(row(node('span','ct-tag',states[c.state]),node('strong','',`${rules[c.rule]||c.rule} · ${c.origin}`),node('p','',c.id)),title);
          const url=input(c.request.url),query=input(lines(c.request.query),'每行 key=value','textarea');
          const headers=input(lines(c.request.headers),'密钥请使用临时变量','textarea');
          const body=input(c.request.body,'无请求体','textarea');
          const inputFields=node('div','ct-fields');inputFields.append(label('查询参数',query),label('请求头',headers));
          const assertions=node('div','ct-stack');
          function assertion(k='',v='') {
            const p=input(k,'例如 /code'), value=input(typeof v==='string'?v:JSON.stringify(v),'期望值');
            const type=select([['string','文本'],['number','数字'],['boolean','布尔'],['object','JSON 或 null']],typeof v);
            const line=row(label('JSON Pointer',p),label('类型',type),label('期望值',value),action('移除',()=>{line.remove();selected.checked=true;}));
            line.read=()=>{
              if(!p.value.startsWith('/')&&p.value!=='')throw new Error('断言路径应以 / 开头。');
              const val=type.value==='string'?value.value:JSON.parse(value.value);
              if(typeof val!==type.value)throw new Error('断言值的类型不匹配。');
              return [p.value,val];
            };assertions.append(line);
          }
          for(const [k,v] of Object.entries(c.request.expect.json_equals||{}))assertion(k,v);
          const add=action('添加业务断言',()=>{assertion();selected.checked=true;});
          const more=details('输入参数与业务断言',label('请求地址',url),inputFields,label(`正文 · ${c.request.body_type}`,body),assertions,add);
          more.open=!!assertions.children.length;
          panel.append(more);
          let template=c.request;
          if(c.suggested)panel.append(details('查看契约变化后的建议输入（已保留人工值）',pre(c.suggested),
            action('采纳建议输入，保留人工断言',()=>{
              template=c.suggested;
              url.value=template.url;query.value=lines(template.query);headers.value=lines(template.headers);
              body.value=template.body||'';selected.checked=true;confirmed.checked=false;more.open=true;
            })));
          panel.oninput=e=>{if(e.target!==selected)selected.checked=true;};
          const [removeLabel,remove]=check('移除已保存用例');
          if(c.state!=='new')panel.append(removeLabel);
          readers.push(()=>{
            if(!selected.checked)return null;
            if(remove.checked)return {id:c.id,remove:true};
            const expect={...c.request.expect,status:code.value?Number(code.value):null,max_ms:max.value?Number(max.value):null,
              json_equals:Object.fromEntries(Array.from(assertions.children,x=>x.read()))};
            if(confirmed.checked&&!expect.status)throw new Error(`请先填写「${name.value}」的预期 HTTP 状态码。`);
            return {id:c.id,name:name.value,confirmed:confirmed.checked,request:{...template,url:url.value,headers:parseRows(headers.value),
              query:parseRows(query.value),body:body.value||null,expect}};
          });
          panel.hidden=only.checked&&c.state==='unchanged';output.append(panel);
        }
        if(!readers.length){output.append(node('p','','当前规则未生成用例。'));return;}
        output.append(action('保存勾选用例',async()=>{
          const selected=readers.map(read=>read()).filter(Boolean);if(!selected.length)throw new Error('请先勾选要保存的用例。');
          await afterSave(await call('contract_save_cases',{source:args.source,operation_id:args.operation_id,base_version:data.version,cases:selected,rules:args.rules}));
        },'primary'));
      },'primary');
      const add=action('加入 QA 计划',async()=>{
        const result=await call('contract_plan',current());if(!result.cases.length)throw new Error('请先生成并保存用例。');
        await window.delivery.addCases(result.cases);
      });
      const run=input('','历史编号','number'),id=input('','已保存的用例编号');
      const inspect=action('对照历史校验',async()=>{
        const result=await call('contract_check',{...current(),case_id:id.value.trim(),run_id:Number(run.value)});
        output.replaceChildren(node('strong','',result.passed?'校验通过':'校验未通过'),pre(result));
      });
      box.append(node('h3','','按契约生成、审核与复用用例'),row(label('规则',rule),label('最多生成',limit),onlyLabel,generate,add),
        node('p','','保存前请确认状态码和业务预期。未确认用例会阻塞提测。历史校验仅读取已有运行，不发送请求。'),
        details('校验已有运行',row(label('运行编号',run),label('用例编号',id),inspect)));
      pane.append(box,output);
    }
    function render(keepSync=false){
      tabs.replaceChildren();if(!keepSync)pane.replaceChildren();info('');
      for(const [key,title,show] of [['sync','同步预览',sync],['docs','文档与版本',docs],['cases','测试用例',cases]]){
        const tab=action(title,()=>{mode=key;render();}); tab.setAttribute('aria-pressed',String(mode===key));
        tab.disabled=key!=='sync'&&!ops.length;tabs.append(tab);if(mode===key&&!keepSync)show();
      }
    }
    const sources=await sourceList(); if(sources.length)source.value=sources[0].key;
    await loadSafe();
  });
})();
