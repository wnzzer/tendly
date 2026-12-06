#!/usr/bin/env node
// Synthetic `agy models` and `agy acp` only. Never launches a shell, model or
// network request. Shaped after what agy 1.5.23 sent in a real, isolated run
// (permission requests name the tool, MCP tools as `mcp_<server>_<tool>`; a
// prompt sent during a turn joins it and the earlier prompt is answered at
// once, without usage; a declined tool ends the turn with nothing said).
import { createInterface } from 'node:readline';
import { appendFileSync } from 'node:fs';
const log=value=>appendFileSync(process.env.TENDLY_CHAT_TEST_LOG,JSON.stringify(value)+'\n');
const send=message=>process.stdout.write(JSON.stringify(message)+'\n');
const args=process.argv.slice(2);
if(args[0]==='models'){
  process.stdout.write('Fetching available models...\ngemini-4-neon-high\tGemini 4 Neon (High)\ngemini-4-neon-low\tGemini 4 Neon (Low)\n');
  process.exit(0);
}
log({event:'args',args});
// An agy that no longer says it takes a system prompt.
const takesPrompt=process.env.TENDLY_AGY_NO_SYSTEM_PROMPT!=='1';
const refuseModeAt=Number(process.env.TENDLY_AGY_REFUSE_MODE_AT);
let sessions=0,asked=0,modeChanges=0,session,held;
const waiting=new Map();
const ask=(method,params)=>new Promise(resolve=>{const id=`agy-${++asked}`;waiting.set(id,resolve);send({jsonrpc:'2.0',id,method,params});});
const update=update=>send({jsonrpc:'2.0',method:'session/update',params:{sessionId:session,update}});
const say=text=>update({sessionUpdate:'agent_message_chunk',content:{type:'text',text}});
const answer=(id,result)=>send({jsonrpc:'2.0',id,result});
const usage={inputTokens:12,outputTokens:4,cachedReadTokens:30};
const opened=()=>({sessionId:session,
  configOptions:[{id:'model',currentValue:'gemini-4-neon',options:[{value:'gemini-4-neon',name:'Gemini 4 Neon'}]},
    {id:'thought_level',currentValue:'high',options:[{value:'low'},{value:'high'}]},
    {id:'mode',currentValue:'default',options:[{value:'default'},{value:'accept-edits'},{value:'auto'},{value:'plan'}]}],
  models:{availableModels:[{modelId:'gemini-4-neon-high'},{modelId:'gemini-4-neon-low'}]}});
const options=[{optionId:'allow',name:'Allow',kind:'allow_once'},{optionId:'deny',name:'Deny',kind:'reject_once'}];
// An agy that names no conversation in what it asks for.
const namesSession=process.env.TENDLY_AGY_PERMISSION_WITHOUT_SESSION!=='1';
const permission=(toolCallId,name,kind,title,rawInput)=>ask('session/request_permission',{...(namesSession?{sessionId:session}:{}),
  toolCall:{sessionUpdate:'tool_call',toolCallId,name,status:'pending',kind,title,rawInput},options});
async function turn(id,text){
  if(text==='hold'){held=id;return;}
  if(text==='broken'){say('⚠ failed to construct executor: tool "mcp_lab_echo" not found in registry');return answer(id,{stopReason:'end_turn'});}
  if(text==='switch'){update({sessionUpdate:'current_mode_update',currentModeId:'accept-edits'});say('Switched.');return answer(id,{stopReason:'end_turn',usage});}
  if(text==='ask'){const reply=await ask('elicitation/create',{sessionId:session,mode:'form',message:'Which branch?',requestedSchema:{type:'object',properties:{branch:{type:'string'}}}});log({event:'elicitation',reply});say('Asked.');return answer(id,{stopReason:'end_turn',usage});}
  if(text==='tools'){
    for(const [call,name,kind,title,input] of [
      ['call-1','mcp_tendly_tendly_ticket','other','Run mcp_tendly_tendly_ticket',{action:'list'}],
      ['call-2','mcp_lab_echo','other','Run mcp_lab_echo',{text:'hi'}],
      ['call-3','write_file','edit','probe.txt',{Path:'/w/probe.txt',Content:'x'}],
      ['call-4','run_command','execute','ls',{CommandLine:'ls'}],
      ['call-5','read_url_content','fetch','https://example.com',{Url:'https://example.com'}],
      ['call-6','invoke_subagent','other','Start a subagent',{Task:'x'}],
    ]){
      update({sessionUpdate:'tool_call',toolCallId:call,status:'pending',kind,title,rawInput:input});
      const reply=await permission(call,name,kind,title,input);
      log({event:'permission',name,reply});
      if(reply?.outcome?.optionId!=='allow'){
        // Like agy: the call fails and the turn ends at once, with nothing said.
        // (Real agy would end the turn here; going on asks about every kind.)
        update({sessionUpdate:'tool_call_update',toolCallId:call,status:'failed',rawOutput:{output:`user denied permission to run ${name}`}});
      }else update({sessionUpdate:'tool_call_update',toolCallId:call,status:'completed',rawOutput:{output:'ok'}});
    }
    return answer(id,{stopReason:'end_turn',usage});
  }
  if(text==='declined'){
    const reply=await permission('call-9','run_command','execute','ls',{CommandLine:'ls'});
    log({event:'permission',name:'run_command',reply});
    update({sessionUpdate:'tool_call_update',toolCallId:'call-9',status:'failed'});
    return answer(id,{stopReason:'end_turn',usage});
  }
  say(`Hello: ${text}`);
  answer(id,{stopReason:'end_turn',usage});
}
createInterface({input:process.stdin}).on('line',line=>{
  const message=JSON.parse(line);log(message);
  if(!message.method){const resolve=waiting.get(message.id);waiting.delete(message.id);resolve?.(message.result??message.error);return;}
  const {id,method,params}=message;
  if(method==='initialize')answer(id,{protocolVersion:1,agentCapabilities:{loadSession:true,_meta:{antigravity:{tier:true,...(takesPrompt?{systemPrompt:{append:true}}:{})}}},authMethods:[]});
  else if(method==='session/new'){session=`agy-session-${++sessions}`;answer(id,opened());}
  else if(method==='session/resume'){session=params.sessionId;answer(id,opened());}
  else if(method==='session/set_mode'&&++modeChanges===refuseModeAt)send({jsonrpc:'2.0',id,error:{code:-32602,message:'Unsupported mode'}});
  else if(method==='session/set_mode'||method==='session/set_config_option')answer(id,{});
  else if(method==='session/cancel'){if(held){answer(held,{stopReason:'cancelled',usage});held=undefined;}}
  else if(method==='session/prompt'){
    const text=params.prompt[0].text;
    // A prompt during a held turn joins it: the held one is answered now,
    // without usage, and the turn ends with the new one's answer.
    // An agy that refuses a prompt during a turn; the turn then ends as usual.
    if(held&&text==='refuse'){send({jsonrpc:'2.0',id,error:{code:-32000,message:'busy'}});const turn=held;held=undefined;setTimeout(()=>{say('Done.');answer(turn,{stopReason:'end_turn',usage});},50);return;}
    if(held){answer(held,{stopReason:'end_turn'});held=undefined;if(text==='hold'){held=id;return;}setTimeout(()=>{say(`Joined: ${text}`);answer(id,{stopReason:'end_turn',usage});},50);return;}
    void turn(id,text);
  }
  else if(id!==undefined)send({jsonrpc:'2.0',id,error:{code:-32601,message:`Unknown method: ${method}`}});
});
