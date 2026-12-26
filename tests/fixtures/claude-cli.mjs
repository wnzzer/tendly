#!/usr/bin/env node
// Synthetic `claude` in stream-json mode only. Never launches a shell, model or
// network request. Each user message names a scenario; the client answers the
// way Claude Code does, so the bridge and the Rust adapter can be compared.
import { createInterface } from 'node:readline';
import { appendFileSync } from 'node:fs';
// The parity suite reads what the client received; run by hand, nothing is logged.
const log=value=>{if(process.env.TENDLY_CHAT_TEST_LOG)appendFileSync(process.env.TENDLY_CHAT_TEST_LOG,JSON.stringify(value)+'\n');};
const send=message=>process.stdout.write(JSON.stringify(message)+'\n');
log({event:'args',args:process.argv.slice(2)});
if (process.env.FIXTURE_WINDOW_PROBE) log({event:'window-probe',probe:process.env.FIXTURE_WINDOW_PROBE,
  prior:!!process.env.FIXTURE_PRIOR,follow:process.env.FIXTURE_FOLLOW,
  window:process.env.CLAUDE_CODE_MAX_CONTEXT_TOKENS,compact:process.env.CLAUDE_CODE_AUTO_COMPACT_WINDOW});
const session='claude-fixture-session';
let turn=0,mode='',holding=false,pending,asked=0;

const success=(request,response={})=>send({type:'control_response',response:{subtype:'success',request_id:request.request_id,response}});
const refuse=(request,error)=>send({type:'control_response',response:{subtype:'error',request_id:request.request_id,error}});
function reply(text='Hello 🦊'){
  const id='msg-'+turn;
  send({type:'stream_event',event:{type:'message_start',message:{id}}});
  send({type:'stream_event',event:{type:'content_block_delta',delta:{type:'text_delta',text:'Hello '}}});
  send({type:'assistant',message:{id,content:[{type:'text',text}],usage:{input_tokens:12,cache_read_input_tokens:30,cache_creation_input_tokens:2,output_tokens:4}}});
}
function result(subtype='success',extra={}){
  send({type:'result',subtype,is_error:subtype!=='success',result:'Hello 🦊',usage:{input_tokens:12,cache_read_input_tokens:30,output_tokens:4},modelUsage:{'claude-fixture':{contextWindow:200000}},...extra});
}
const done=()=>{reply();result();};
const permission=(name,input,extra={})=>{
  pending={request_id:'approval-'+(++asked),request:{subtype:'can_use_tool',tool_name:name,tool_use_id:'tool-'+turn,input,...extra}};
  send({type:'assistant',message:{id:'tools-'+turn,content:[{type:'tool_use',id:'tool-'+turn,name,input}]}});
  send({type:'control_request',...pending});
};

function begin(text){
  turn++;mode=text;
  // A gateway scenario runs a model Claude Code does not recognise, which is
  // where it fills in its own 1M window.
  const resolved=text.startsWith('gateway-usage')?'gpt-6.2-sol':process.argv.includes('resumed-fable-session')?'claude-fable-5-2':'claude-sonnet-5-fixture';
  send({type:'system',subtype:'init',session_id:session,model:resolved,slash_commands:['review','compact']});
  // `FIXTURE_WORKS_ON` is a pattern of messages this client sets to work on,
  // staying in the turn as it does for `hold`, rather than answering at once.
  if(process.env.FIXTURE_WORKS_ON&&new RegExp(process.env.FIXTURE_WORKS_ON).test(text))mode=text='hold';
  switch(text){
    case 'hold':holding=true;send({type:'tool_progress',tool_use_id:'hold-'+turn,tool_name:'Fixture wait'});return;
    case 'tools':
      send({type:'stream_event',event:{type:'content_block_start',content_block:{type:'tool_use',id:'read-'+turn,name:'Read',input:{}}}});
      send({type:'assistant',message:{id:'tools-'+turn,content:[{type:'text',text:'Looking.'},{type:'tool_use',id:'read-'+turn,name:'Read',input:{file_path:'src/main.rs'}},{type:'tool_use',id:'bash-'+turn,name:'Bash',input:{command:'ls'}}],usage:{input_tokens:40,output_tokens:2}}});
      send({type:'tool_progress',tool_use_id:'bash-'+turn,tool_name:'Bash'});
      send({type:'user',message:{content:[{type:'tool_result',tool_use_id:'read-'+turn,content:'fn main() {}'},{type:'tool_result',tool_use_id:'bash-'+turn,is_error:true,content:[{type:'text',text:'ls: denied'},{type:'image'}]}]}});
      done();return;
    case 'approve':
      return permission('Bash',{command:'rm -rf /tmp/fixture-outside',description:'Remove fixture output'},{decision_reason:'Bash is not allowed in this mode',blocked_path:'/tmp/fixture-outside',title:'Allow Bash to remove output?',permission_suggestions:[{type:'addRules',rules:[{toolName:'Bash'}],behavior:'allow',destination:'localSettings'},'not an update',{rules:[]}]});
    case 'write':return permission('Write',{file_path:'notes.md',content:'hi'});
    // What the client says about the ask, as its own fields: a safety check
    // that needs a person, the same words with no such field, and the
    // auto-mode check handing the call over.
    case 'danger':return permission('Bash',{command:'rm -rf tok/*'},{decision_reason:"Dangerous rm operation on 'tok/*': Claude Code can't follow the directory changes in this command, so it can't tell what that would remove. This requires explicit approval and cannot be auto-allowed by permission rules.",decision_reason_type:'safetyCheck',classifier_approvable:false,title:'Allow Bash?'});
    case 'danger-words':return permission('Bash',{command:'rm -rf tok/*'},{decision_reason:'This requires explicit approval and cannot be auto-allowed by permission rules.',title:'Allow Bash?'});
    case 'classifier':return permission('Bash',{command:'curl https://example.com'},{decision_reason:'The auto mode check handed this call to you.',decision_reason_type:'classifier',title:'Allow Bash?'});
    case 'sensitive':return permission('Write',{file_path:'/repo/.git/config'},{decision_reason:'Claude Code cannot ask about this path automatically.',decision_reason_type:'safetyCheck',classifier_approvable:true,blocked_path:'/repo/.git/config',title:'Allow Write?'});
    case 'ask':
      return permission('AskUserQuestion',{questions:[{header:'Format',question:'Which format?',multiSelect:false,options:[{label:'Brief',description:'One line'},{label:'Long'}]},{question:'Which parts?',multiSelect:true,options:[{label:'API'},{label:'UI'}]}]},{requires_user_interaction:true});
    case 'ask-invalid':return permission('AskUserQuestion',{questions:[{question:'Same?'},{question:'Same?'}]});
    case 'interaction':return permission('Bash',{command:'login'},{requires_user_interaction:true});
    case 'unsupported':pending={request_id:'other-'+(++asked),request:{subtype:'elicitation',server:'fixture'}};send({type:'control_request',...pending});return;
    case 'dialog':holding=true;send({type:'control_request',request_id:'dialog-'+(++asked),request:{subtype:'request_user_dialog',dialog:'login'}});return;
    case 'withdrawn':
      permission('Edit',{file_path:'a.txt'});
      send({type:'control_cancel_request',request_id:pending.request_id});pending=undefined;done();return;
    case 'subagent':
      send({type:'assistant',message:{id:'lead-'+turn,content:[{type:'tool_use',id:'task-'+turn,name:'Task',input:{description:'Survey the code',prompt:'Look around'}}]}});
      send({type:'system',subtype:'task_started',task_id:'t-'+turn,tool_use_id:'task-'+turn,description:'Survey the code',task_type:'local_agent',is_backgrounded:true});
      send({type:'assistant',parent_tool_use_id:'task-'+turn,message:{content:[{type:'text',text:'  Reading the tree  '},{type:'tool_use',id:'grep-'+turn,name:'Grep',input:{pattern:'TODO',path:'/repo/src/lib.rs'}}]}});
      send({type:'user',parent_tool_use_id:'task-'+turn,message:{content:[{type:'tool_result',tool_use_id:'grep-'+turn,content:'lib.rs:3: TODO'}]}});
      send({type:'system',subtype:'task_progress',task_id:'t-'+turn,summary:'Searching',usage:{total_tokens:900,tool_uses:1,duration_ms:1200}});
      send({type:'system',subtype:'task_progress',task_id:'t-'+turn,summary:'Searching'});
      send({type:'system',subtype:'task_progress',task_id:'t-'+turn,summary:'Reading'});
      send({type:'system',subtype:'task_updated',task_id:'t-'+turn,patch:{is_backgrounded:true}});
      send({type:'user',message:{content:[{type:'tool_result',tool_use_id:'task-'+turn,content:'Started in the background.'}]}});
      done();
      // The task ends after the turn that started it.
      send({type:'system',subtype:'task_notification',task_id:'t-'+turn,status:'completed',summary:'Found 1 TODO',usage:{total_tokens:2000,tool_uses:3,duration_ms:5000}});
      send({type:'system',subtype:'task_started',task_id:'sh-'+turn,tool_use_id:'task-'+turn,task_type:'local_bash',description:'npm test'});
      send({type:'system',subtype:'task_notification',task_id:'sh-'+turn,status:'failed'});
      return;
    case 'resume':
      // A background subagent finishes, and SendMessage resumes it: the same
      // task under a new card, whose output still names the first card.
      send({type:'assistant',message:{id:'lead-'+turn,content:[{type:'tool_use',id:'task-'+turn,name:'Agent',input:{description:'Fix it',prompt:'Fix',run_in_background:true}}]}});
      send({type:'system',subtype:'task_started',task_id:'t-'+turn,tool_use_id:'task-'+turn,description:'Fix it',task_type:'local_agent',is_backgrounded:true});
      send({type:'user',message:{content:[{type:'tool_result',tool_use_id:'task-'+turn,content:'Async agent launched.'}]}});
      send({type:'system',subtype:'task_notification',task_id:'t-'+turn,status:'completed',summary:'Done once'});
      send({type:'assistant',message:{id:'lead-b-'+turn,content:[{type:'tool_use',id:'send-'+turn,name:'SendMessage',input:{to:'agent-1',message:'Again'}}]}});
      send({type:'system',subtype:'task_started',task_id:'t-'+turn,tool_use_id:'send-'+turn,description:'Fix it',task_type:'local_agent',is_backgrounded:true});
      send({type:'user',message:{content:[{type:'tool_result',tool_use_id:'send-'+turn,content:'Resuming agent'}]}});
      done();
      send({type:'assistant',parent_tool_use_id:'task-'+turn,message:{content:[{type:'text',text:'Fixing again'}]}});
      send({type:'system',subtype:'task_notification',task_id:'t-'+turn,status:'completed',summary:'Done twice'});
      // Output that arrives after both ended reopens nothing.
      send({type:'assistant',parent_tool_use_id:'task-'+turn,message:{content:[{type:'text',text:'Late line'}]}});
      return;
    case 'background':
      done();
      // A background command it waited on finished: it carries on by itself.
      reply('Carried on');result();
      return;
    case 'fail-auth':reply();result('error_during_execution',{errors:['OAuth token is not supported for this endpoint']});return;
    case 'fail':result('error_max_turns',{result:''});return;
    // What the client sends when the endpoint refuses a request: a synthetic
    // assistant message, then a result that still says `success`.
    case 'fail-401':{
      const said='Failed to authenticate. API Error: 401 bad key';
      send({type:'assistant',error:'authentication_failed',is_api_error_message:true,api_error_status:401,message:{id:'error-'+turn,model:'<synthetic>',content:[{type:'text',text:said}]}});
      result('success',{is_error:true,api_error_status:401,terminal_reason:'api_error',result:said});return;
    }
    case 'result-only':result();return;
    // Load scenarios for the long-conversation harness: a full reply with
    // the parts that cost the most to render, and a reply streamed at speed.
    case 'seed':{
      const code=Array.from({length:30},(_,i)=>`  let value_${i} = compute(${i}); // step ${i}`).join('\n');
      const text=`## Turn ${turn}\n\nHere is what changed:\n\n- the parser now keeps its place\n- **the cache** is bounded\n- \`compact_deltas\` runs once\n\n\`\`\`rust\nfn main() {\n${code}\n}\n\`\`\`\n\n| file | lines |\n| --- | --- |\n| a.rs | 120 |\n| b.rs | 48 |\n\nThat is all for turn ${turn}.`;
      send({type:'assistant',message:{id:'tools-'+turn,content:[{type:'tool_use',id:'read-'+turn,name:'Read',input:{file_path:'src/lib.rs'}},{type:'tool_use',id:'bash-'+turn,name:'Bash',input:{command:'cargo test'}}]}});
      send({type:'user',message:{content:[{type:'tool_result',tool_use_id:'read-'+turn,content:'fn lib() {}\n'.repeat(40)},{type:'tool_result',tool_use_id:'bash-'+turn,content:'test result: ok. 12 passed'}]}});
      reply(text);result();return;
    }
    // A gateway that counts only when the stream ends: `message_start` has no
    // usage, the assistant message carries a placeholder of zeros, and the real
    // numbers arrive in `message_delta`. Anthropic's own delta states output
    // tokens only, so this is the one place such a gateway reports a prompt.
    case 'gateway-usage':{
      const id='msg-'+turn;
      send({type:'stream_event',event:{type:'message_start',message:{id}}});
      send({type:'stream_event',event:{type:'content_block_delta',delta:{type:'text_delta',text:'Hello '}}});
      send({type:'assistant',message:{id,content:[{type:'text',text:'Hello 🦊'}],usage:{input_tokens:0,output_tokens:0,service_tier:'standard'}}});
      send({type:'stream_event',event:{type:'message_delta',delta:{stop_reason:'end_turn'},usage:{input_tokens:187,cache_creation_input_tokens:0,cache_read_input_tokens:88448,output_tokens:5}}});
      send({type:'result',subtype:'success',is_error:false,result:'Hello 🦊',usage:{input_tokens:187,cache_read_input_tokens:88448,output_tokens:5},modelUsage:{'gpt-6.2-sol':{contextWindow:1000000}}});
      return;
    }
    // The same endpoint, whose stream ends without ever stating the prompt: the
    // client kept its zeros, and those are no reading of anything.
    case 'gateway-usage-none':{
      const id='msg-'+turn;
      send({type:'stream_event',event:{type:'message_start',message:{id}}});
      send({type:'stream_event',event:{type:'content_block_delta',delta:{type:'text_delta',text:'Hello '}}});
      send({type:'stream_event',event:{type:'message_delta',delta:{stop_reason:'end_turn'},usage:{output_tokens:5}}});
      send({type:'assistant',message:{id,content:[{type:'text',text:'Hello 🦊'}],usage:{input_tokens:0,output_tokens:0,service_tier:'standard'}}});
      send({type:'result',subtype:'success',is_error:false,result:'Hello 🦊',usage:{output_tokens:5},modelUsage:{'gpt-6.2-sol':{contextWindow:1000000}}});
      return;
    }
    case 'mode-change':send({type:'system',subtype:'status',permissionMode:'acceptEdits'});done();return;
    default:{
      // `tendly-call {"name":…,"arguments":…}` calls one of Tendly's tools as
      // this session, the way the real client does through its MCP server.
      const call=/tendly-call (\{.*\})\s*$/m.exec(text);
      if(call&&process.env.TENDLY_URL){
        fetch(process.env.TENDLY_URL.replace(/\/$/,'')+'/api/agent/call',{method:'POST',headers:{'content-type':'application/json','x-tendly-client':'agent',authorization:'Bearer '+process.env.TENDLY_AGENT_TOKEN},body:call[1]})
          .then(response=>response.text()).catch(error=>String(error))
          .then(body=>{reply('tendly-call: '+body.slice(0,400));result();});
        return;
      }
    }
      if(text.startsWith('stream:')){
        const pieces=Number(text.slice(7))||200,id='msg-'+turn;let sent=0;
        send({type:'stream_event',event:{type:'message_start',message:{id}}});
        const timer=setInterval(()=>{
          send({type:'stream_event',event:{type:'content_block_delta',delta:{type:'text_delta',text:sent%40===39?'\n\n':`word${sent} `}}});
          if(++sent>=pieces){clearInterval(timer);reply('streamed '+pieces+' pieces');result();}
        },15);
        return;
      }
      done();
  }
}

// The depth is a flag setting: `--effort` or the last one applied, and the
// client's own where neither names one. `set_model` takes an effort and
// ignores it, as Claude Code does.
const effortFlag=process.argv.indexOf('--effort');
let effort=effortFlag<0?null:process.argv[effortFlag+1]||null;
for await(const line of createInterface({input:process.stdin})){
  const message=JSON.parse(line);log(message);
  if(message.type==='control_request'){
    const request=message.request;
    if(request.subtype==='initialize'){success(message,{commands:[{name:'review',description:'Review'},'compact',{nameless:true}],models:[{value:'default',displayName:'Default (Sonnet)'},{value:'sonnet',displayName:'Sonnet',supportsEffort:true,supportedEffortLevels:['low','medium','high']},{value:'opus',displayName:'Opus',description:'Fixture opus'},{displayName:'no value'}]});continue;}
    if(request.subtype==='set_model'){if(request.model==='refused-model')refuse(message,'API error: 400 availability probe refused');else{send({type:'user',isReplay:true,uuid:'model-echo-'+request.model,message:{role:'user',content:'<local-command-stdout>Set model to `'+request.model+'`</local-command-stdout>'}});success(message);}continue;}
    // The status that follows comes a moment later: written in the same chunk,
    // the bridge reads it before its awaited answer and reports the mode twice.
    if(request.subtype==='set_permission_mode'){success(message,{mode:request.mode});setTimeout(()=>send({type:'system',subtype:'status',permissionMode:request.mode}),50);continue;}
    if(request.subtype==='apply_flag_settings'){
      // `FIXTURE_REFUSED_EFFORT` is a level this client keeps out, silently.
      const level=request.settings.effortLevel;
      if(level!==process.env.FIXTURE_REFUSED_EFFORT)effort=level;
      success(message);continue;
    }
    if(request.subtype==='get_settings'){success(message,{applied:{effort:effort??'medium'}});continue;}
    if(request.subtype==='interrupt'){success(message);if(holding){holding=false;result('error_during_execution');}continue;}
    refuse(message,'Unknown control request');continue;
  }
  if(message.type==='control_response'){
    const answer=message.response;
    if(!pending||answer.request_id!==pending.request_id)continue;
    const asking=pending;pending=undefined;
    if(answer.subtype==='error'){result();continue;}
    const behavior=answer.response.behavior;
    send({type:'user',message:{content:[{type:'tool_result',tool_use_id:asking.request.tool_use_id,is_error:behavior==='deny',content:behavior==='deny'?answer.response.message:'done'}]}});
    if(answer.response.interrupt){result('error_during_execution');continue;}
    done();continue;
  }
  if(message.type==='user'){
    const {content}=message.message;
    const text=Array.isArray(content)?content.filter(block=>block.type==='text').map(block=>block.text).join('\n'):content;
    // Which endpoint a message was delivered under, for the runs that switch.
    if(process.env.FIXTURE_NAMED)log({event:'received',endpoint:process.env.FIXTURE_NAMED,text});
    const replay=()=>send({type:'user',isReplay:true,uuid:message.uuid,message:message.message});
    // Read inside `hold`'s turn as `join` is, but answered only after more than a
    // page of history: `join-steps` works on in silence, `join-updates` also says
    // something now and then.
    if(holding&&(text==='join-steps'||text==='join-updates')){
      holding=false;replay();
      for(let step=0;step<1030;step++){
        if(text==='join-updates'&&step%12===0)send({type:'assistant',message:{id:'update-'+turn+'-'+step,content:[{type:'text',text:'Update '+step}]}});
        else send({type:'tool_progress',tool_use_id:'step-'+turn+'-'+step,tool_name:'Step '+step});
      }
      done();continue;
    }
    // Written while `hold` runs: `join` is read inside that turn, `late` only
    // after it ended, so it runs as a turn of its own.
    if(holding&&(text==='join'||text==='late')){
      holding=false;
      if(text==='join'){replay();done();}
      else{done();turn++;replay();done();}
      continue;
    }
    replay();begin(text);continue;
  }
}
