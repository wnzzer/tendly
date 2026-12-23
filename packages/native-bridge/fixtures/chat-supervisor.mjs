// Deterministic transport fixture. Never launches a CLI or contacts a model.
import { createInterface } from 'node:readline';
let turn, heldReview;
const emit = value => process.stdout.write(JSON.stringify(value) + '\n');
for await (const line of createInterface({input:process.stdin})) {
  const job=JSON.parse(line);
  if(job.type==='init') {if(job.full_trust) emit({type:'settings',permission_mode:'danger'});emit({type:'ready',native_session_id:job.resume_id || 'fixture-native-thread'});}
  if(job.type==='message') {
    turn=job.id;
    const said=String(job.content);
    if(said.includes('SIMULATE_STALL_BEFORE_TURN')) continue;
    emit({type:'turn',id:turn,status:'running'});
    heldReview=said.startsWith('Review ticket ') && said.includes('SIMULATE_REVIEW_HOLD');
    // A reviewer that stays in its turn until it is interrupted.
    if(said.startsWith('Review ticket ') && said.includes('SIMULATE_REVIEW_BUSY')) continue;
    if(said.includes('SIMULATE_QUOTA')) {emit({type:'message',id:'answer-'+turn,role:'assistant',text:'⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 3h51m26s.',delta:false});emit({type:'turn',id:turn,status:'completed'});}
    else if(said.includes('SIMULATE_FAIL')) {emit({type:'error',message:'The model crashed'});emit({type:'turn',id:turn,status:'failed'});}
    else if(said.includes('SIMULATE_EXIT')) {emit({type:'turn',id:turn,status:'interrupted'});process.exit(3);}
    else if(heldReview || job.content==='APPROVAL' || said.includes('SIMULATE_APPROVAL')) emit({type:'approval',id:'fixture-approval',title:'Fixture command approval',text:'A synthetic operation only',choices:['accept','decline','cancel']});
    else if(said.includes('SIMULATE_AUTO_APPROVAL')) {emit({type:'approval',id:'fixture-auto-approval',title:'Fixture granted request',text:'A synthetic operation only',choices:['accept','decline'],automatic:true});emit({type:'turn',id:turn,status:'completed'});}
    else if(said.includes('SIMULATE_STALL_TOOL')) emit({type:'tool',id:'fixture-stalled-tool',name:'Command',status:'running',text:'synthetic command'});
    else if(job.content!=='WAIT' && !said.includes('SIMULATE_STALL')) {
      if(said.includes('ECHO_CONTENT')) emit({type:'message',id:'answer-'+turn,role:'assistant',text:'echo: '+said,delta:false});
      emit({type:'message',id:'answer-'+turn,role:'assistant',text:'fixture ',delta:true});
      emit({type:'message',id:'answer-'+turn,role:'assistant',text:'reply',delta:true});
      emit({type:'usage',input_tokens:3,output_tokens:2});
      emit({type:'turn',id:turn,status:'completed'});
    }
  }
  if(job.type==='approval') {
    emit({type:'approval_resolved',id:job.request_id});
    emit({type:'tool',id:'fixture-tool',name:'Fixture',status:job.decision==='accept'?'completed':'failed',text:job.decision});
    const failed=heldReview && job.decision==='decline';
    if(failed) emit({type:'error',message:'model_not_found in active round'});
    emit({type:'turn',id:turn,status:failed?'failed':'completed'});
  }
  // `max` is a depth this client turns down.
  if(job.type==='model') {
    if(job.effort==='max') emit({type:'error',message:'max is not offered'});
    else emit({type:'settings',...(job.model?{model:job.model}:{}),...(job.effort&&job.effort!=='default'?{effort:job.effort}:{}),...(job.effort_default?{effort_default:true}:{})});
  }
  if(job.type==='interrupt') {emit({type:'approval_resolved',id:'fixture-approval'});emit({type:'turn',id:turn,status:'interrupted'});}
  if(job.type==='shutdown') {emit({type:'exit'});break;}
}
