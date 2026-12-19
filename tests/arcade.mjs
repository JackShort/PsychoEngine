// Standalone black-box player test. No generated world, remote fonts or external
// services. Browser input and the player/worker protocol are exercised separately
// from the engine's headless simulation and real exported-game tests.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {delay,openGPU,observe,serve} from './harness.mjs'

const out='target/arcade-lab',root=path.join(out,'build'),app=path.join(root,'app')
fs.mkdirSync(path.join(app,'audio'),{recursive:true})
for(const [a,b=a] of [['arcade.mjs','main.mjs'],['arcade.css','style.css'],['audio.mjs'],['hud.mjs'],['input.mjs'],['dom-input.mjs'],['support.mjs']]){
  fs.copyFileSync('web/'+a,path.join(app,b))
}
fs.copyFileSync('tests/arcade-fixture.mjs',path.join(app,'runtime.mjs'))
fs.writeFileSync(path.join(root,'index.html'),fs.readFileSync('web/arcade.html','utf8')
  .replaceAll('{{TITLE}}','Soundings').replaceAll('{{BUILD}}','testing').replaceAll('{{APP}}','app'))
const wav=Buffer.alloc(44+16000)
wav.write('RIFF');wav.writeUInt32LE(wav.length-8,4);wav.write('WAVEfmt ',8);wav.writeUInt32LE(16,16)
wav.writeUInt16LE(1,20);wav.writeUInt16LE(1,22);wav.writeUInt32LE(16000,24);wav.writeUInt32LE(32000,28)
wav.writeUInt16LE(2,32);wav.writeUInt16LE(16,34);wav.write('data',36);wav.writeUInt32LE(16000,40)
for(let i=0;i<8000;i++)wav.writeInt16LE(Math.round(9000*Math.sin(i/16000*2*Math.PI*817)*Math.exp(-i/2400)),44+i*2)
fs.writeFileSync(path.join(app,'audio','note.wav'),wav)
fs.writeFileSync(path.join(app,'manifest.json'),JSON.stringify({build:'testing',schema:1,
  files:{'audio/note.wav':{bytes:wav.length,sha256:createHash('sha256').update(wav).digest('hex')}}}))
const game={
  name:'Soundings',id:'soundings',seed:1,description:'Send a signal across the ridge. Collect the echoes before night falls.',
  play:{
    ui:{title:'Soundings',eyebrow:'Listening station 03',start:'Start survey',win:'Transmission clear',style:'precision',crosshair:'ring',
      stats:[{id:'range',label:'Energy',max:100,segments:10},{id:'collect',label:'Echoes',style:'score'},
        {id:'left',label:'Time',style:'clock'},{id:'alt',label:'Altitude',slot:'right',suffix:' m'}]},
    controls:{look:true,actions:[{id:'pulse',key:'Space',label:'Pulse',mouse:0},{id:'finish',key:'KeyE',label:'Send'},
      {id:'recover',key:'KeyR',label:'Recover',touch:false},{id:'fail',key:'KeyF',label:'Interrupt',touch:false}]},
    audio:{ambient:'wind',music:'cinematic',cues:{signal:{file:'note',preset:'chime',caption:'A high tone'}}}
  }
}
const variants=[
  ['precision','Soundings','left'],['bold','Beyond\nthe Line','left'],
  ['classic','Sea of Glass','center'],['noir','Last\nWhisper','right']
]
async function inputDevices(page,inspect){
  const until=async fn=>{
    const start=Date.now()
    while(!fn(await inspect())){
      if(Date.now()-start>2400)throw Error('Input condition timed out: '+String(fn))
      await delay(25)
    }
  }
  await page.mouse.move(330,385)
  await page.mouse.down()
  await page.mouse.move(560,216,{steps:5})
  await until(r=>r.input.levels.pulse===1&&r.metrics.input.some(v=>v.values.lookX>0&&v.values.lookY>0))
  await page.mouse.up()
  await until(r=>!r.input.levels.pulse)
  await page.keyboard.down('a')
  await until(r=>r.input.levels.moveX===-1)
  await page.evaluate(()=>dispatchEvent(new Event('blur')))
  await until(r=>r.phase==='paused'&&!r.input.active)
  await page.keyboard.up('a')
  await page.locator('#resume').click()
  await until(r=>!Object.keys(r.input.levels).length)
  // Virtual devices exercise the real browser polling and reconnect paths.
  await page.evaluate(()=>{
    const motor=calls=>({playEffect:(...a)=>{calls.push(a);return Promise.resolve('complete')},reset:()=>Promise.resolve()})
    window.pad={index:8,connected:true,buttons:Array.from({length:16},(_,i)=>({pressed:i===0})),axes:[1,0,0,0],calls:[]}
    window.pad.vibrationActuator=motor(window.pad.calls)
    window.other={index:3,connected:false,buttons:Array.from({length:16},()=>({pressed:false})),axes:[0,0,0,0],calls:[]}
    window.other.vibrationActuator=motor(window.other.calls)
    Object.defineProperty(navigator,'getGamepads',{value:()=>[null,window.other,window.pad].filter(p=>!p||p.connected)})
  })
  await until(r=>r.input.controller===8)
  await delay(90)
  assert.deepEqual((await inspect()).input.levels,{})
  await page.evaluate(()=>{window.pad.buttons[0].pressed=false;window.pad.axes.fill(0)})
  await delay(95)
  await page.evaluate(()=>{window.pad.buttons[0].pressed=true;window.pad.axes=[.72,-.5,.67,.52]})
  await until(r=>r.input.levels.moveX>0&&r.input.levels.moveY>0&&r.input.levels.lookY<0&&r.input.levels.pulse===1)
  // The fixture answers each pulse with a rumble cue for the controller in use.
  await until(r=>r.input.haptics.last?.reached===1)
  assert.deepEqual(await page.evaluate(()=>window.pad.calls[0]),
    ['dual-rumble',{startDelay:0,duration:200,strongMagnitude:.6,weakMagnitude:.3}])
  // Plug in a second controller. It takes over on a press while the first
  // rests, without pausing, and its held button waits for a release.
  await page.evaluate(()=>{window.pad.buttons[0].pressed=false;window.pad.axes.fill(0);window.other.connected=true})
  await until(r=>!r.input.levels.pulse)
  await delay(90)
  assert.equal((await inspect()).input.controller,8)
  await page.evaluate(()=>{window.other.buttons[0].pressed=true})
  await until(r=>r.input.controller===3)
  await delay(90)
  assert.deepEqual([(await inspect()).input.levels,(await inspect()).phase],[{},'playing'])
  await page.evaluate(()=>{window.other.buttons[0].pressed=false})
  await delay(90)
  const before=(await inspect()).input.haptics.delivered
  await page.evaluate(()=>{window.other.buttons[0].pressed=true})
  await until(r=>r.input.levels.pulse===1&&r.input.haptics.delivered>before)
  assert.deepEqual(await page.evaluate(()=>[window.other.calls.length,window.pad.calls.length]),[1,1])
  // Unplugging the controller in use pauses. The remaining one is adopted.
  await page.evaluate(()=>{window.other.connected=false})
  await until(r=>r.phase==='paused'&&r.input.controller===8)
  await page.evaluate(()=>{window.pad.connected=false})
  await until(r=>r.input.controller===-1)
  await page.locator('#guide').click()
  await page.check('#pointerLock')
  await page.locator('#close').click()
  await page.locator('#resume').click()
  await page.waitForFunction(()=>document.pointerLockElement||document.getElementById('status').textContent.includes('capture'))
  if((await inspect()).input.locked){
    await page.evaluate(()=>document.exitPointerLock())
    await until(r=>r.phase==='paused')
    console.log('PASS pointer lock acquisition and release')
  }else console.log('PASS pointer lock unavailable, drag fallback',(await inspect()).input.lockError)
}
async function multiTouch(page,inspect){
  const cdp=await page.context().newCDPSession(page)
  const stick=await page.locator('#stick').boundingBox()
  const fire=await page.locator('#touchActions button[data-ref="pulse+"]').boundingBox()
  const point=(id,b)=>({id,x:b.x+b.width/2,y:b.y+b.height/2})
  const move=point(1,stick),pulse=point(2,fire)
  const touch=(type,touchPoints)=>cdp.send('Input.dispatchTouchEvent',{type,touchPoints})
  await touch('touchStart',[move])
  await touch('touchStart',[move,pulse])
  move.x+=30;move.y-=12
  await touch('touchMove',[move,pulse])
  await delay(140)
  const a=(await inspect()).input.levels
  assert.equal(a.pulse,1)
  assert.ok(a.moveX>.5&&a.moveY>0)
  await touch('touchEnd',[])
  await delay(160)
  assert.deepEqual((await inspect()).input.levels,{})
  await cdp.detach()
}
async function offlineAudio(page){
  const result=await page.evaluate(async()=>{
    const {Mixer}=await import('./app/audio.mjs')
    const rms=data=>Math.sqrt(data.reduce((s,v)=>s+v*v,0)/data.length)
    const peak=data=>data.reduce((s,v)=>Math.max(s,Math.abs(v)),0)
    const sampleRate=32000
    async function render(config,events){
      const ctx=new OfflineAudioContext(2,sampleRate*2,sampleRate)
      const mixer=new Mixer(config,{sound:true,volume:.7,music:.56,ambient:.76,effects:.89},'test')
      mixer.install(ctx)
      mixer.scene('playing',0)
      mixer.camera={eye:[0,0,0],target:[0,0,-1]}
      for(const [i,e]of events.entries())mixer.play(e.cue,e,i*.077)
      const rendering=ctx.startRendering()
      mixer.update(0,{camera:mixer.camera,tension:.58})
      const buf=await rendering
      const left=buf.getChannelData(0),right=buf.getChannelData(1)
      return {left:rms(left),right:rms(right),peak:Math.max(peak(left),peak(right)),scheduled:mixer.scheduled,dropped:mixer.dropped}
    }
    const output=[]
    output.push(await render({reverb:0},[{cue:'ping',at:[3,0,-1]}]))
    for(const [ambient,music] of [['wind','cinematic'],['rain','tension'],['hum','pulse'],['crowd','groove']]){
      output.push(await render({ambient,music},[]))
    }
    const names='zap burst impact boom boost charge shield warning beep ping pickup chime score win lose bounce swish rim step squeak breath heartbeat creak door knock click rumble whoosh rustle bell'.split(' ')
    for(let i=0;i<names.length;i+=10)output.push(await render({},names.slice(i,i+10).map(cue=>({cue}))))
    return output
  })
  assert.ok(result[0].right>3*result[0].left)
  for(const r of result){
    assert.ok(r.right>.0005&&r.peak<1,JSON.stringify(r))
    assert.equal(r.dropped,0)
  }
  assert.equal(result.slice(-3).reduce((n,r)=>n+r.scheduled,0),30)
  console.log('PASS offline stereo PCM',result.map(r=>r.peak.toFixed(3)))
}
const server=await serve(root)
let browser
try{
  browser=await openGPU()
  for(const [style,title,align] of variants){
    const small=style==='classic'
    fs.writeFileSync(path.join(app,'fixture.json'),JSON.stringify({...game,play:{...game.play,ui:{...game.play.ui,title,style,align}}}))
    const page=await browser.newPage({viewport:small?{width:390,height:844}:{width:1366,height:768},hasTouch:small,deviceScaleFactor:1})
    const errors=observe(page),outside=[]
    page.on('request',r=>{if(!r.url().startsWith(server.url)&&!r.url().startsWith('data:'))outside.push(r.url())})
    page.setDefaultTimeout(4200)
    const phase=name=>page.waitForSelector('body[data-phase='+name+']')
    const snapshot=async name=>page.screenshot({path:path.join(out,style+'-'+name+'.png'),animations:'disabled'})
    const inspect=()=>page.evaluate(async()=>(await import('./app/main.mjs')).inspect())
    const click=id=>page.locator('#'+id).click()
    const key=k=>page.keyboard.press(k)
    try{
      await page.goto(server.url)
      await phase('menu')
      await snapshot('menu')
      assert.equal((await inspect()).audio.state,'locked')
      await click('begin');await phase('playing');await delay(200)
      await snapshot('world')
      const info=await inspect()
      assert.equal(info.hud.stats.length,4)
      assert.equal(info.hud.markers.length,3)
      assert.equal(info.hud.markers[1].offscreen,true)
      assert.equal(info.audio.state,'running')
      assert.deepEqual(info.audio.errors,[])
      assert.deepEqual(info.audio.files,['note'])
      if(style==='precision'){
        await page.keyboard.down('w')
        await page.keyboard.down('Space')
        await delay(490)
        await snapshot('input')
        const event=await inspect()
        assert.equal(event.input.levels.moveY,1)
        assert.equal(event.input.levels.pulse,1)
        assert.ok(event.hud.meter)
        assert.equal(event.audio.history.at(-1).file,'note')
        assert.equal(event.hud.caption,'A high tone')
        await page.keyboard.up('Space')
        await page.keyboard.up('w')
        await key('Escape');await phase('paused');await snapshot('paused')
        await click('save')
        await page.getByText('Game saved').waitFor()
        await click('settings');await snapshot('options')
        await page.selectOption('#quality','compact')
        await click('close');await delay(240)
        assert.equal((await inspect()).quality,'compact')
        await click('guide');await snapshot('controls')
        await page.locator('#keys button[data-ref="pulse+"]').click()
        await key('j');await click('close')
        await click('resume');await key('j');await delay(200)
        assert.equal((await inspect()).hud.stats[1].value,2)
        await click('pause');await phase('paused')
        await click('saves');await snapshot('saves')
        await page.locator('#file').setInputFiles({name:'different.json',mimeType:'application/json',buffer:Buffer.from('{"simulation":"other"}')})
        await page.locator('#panelStatus').filter({hasText:'different game'}).waitFor()
        await page.locator('.slot[data-slot=manual]').getByText('Replay').click()
        await phase('replay');await delay(180)
        await snapshot('replay')
        await page.locator('#scrub').press('Home')
        await delay(145)
        const cursor=await inspect()
        assert.equal(cursor.tick,0)
        assert.equal(cursor.replay.paused,true)
        assert.equal(cursor.hud.stats[1].value,0)
        await click('playback');await delay(155)
        assert.ok((await inspect()).tick>0)
        await click('leaveReplay')
        await phase('menu');await page.reload();await phase('menu')
        await click('resume');await phase('playing');await delay(140)
        assert.equal((await inspect()).hud.stats[1].value,2)
        await key('r');await phase('paused')
        assert.equal((await inspect()).metrics.recoveries,1)
        await click('restart');await phase('playing')
        await key('e');await phase('result');await snapshot('result')
        await click('begin');await phase('playing')
        assert.equal((await inspect()).hud.stats[1].value,0)
        await key('f');await phase('failure');await snapshot('failure')
      }else if(small){
        await page.locator('#touchActions button[data-ref="pulse+"]').tap()
        await delay(160)
        assert.equal((await inspect()).hud.stats[1].value,1)
        await multiTouch(page,inspect)
        await page.setViewportSize({width:844,height:390})
        await delay(140);await snapshot('landscape')
        const turned=await inspect()
        assert.ok(turned.width>turned.height,'rotation resized the game to '+turned.width+'x'+turned.height)
      }else if(style==='bold')await inputDevices(page,inspect)
      else await offlineAudio(page)
      assert.deepEqual(errors,[])
      assert.deepEqual(outside,[])
      // Automatic quality: a touch phone gets the Mobile tier, a desktop window never
      // does. The precision run switches to Compact by hand above.
      if(style!=='precision')assert.equal(info.quality==='mobile',small,style+' picked '+info.quality)
      console.log('PASS',style,info.width+'x'+info.height,info.quality)
    }catch(e){
      console.error((await page.locator('body').innerText()).slice(-540))
      await snapshot('error')
      throw e
    }finally{await page.close()}
  }
  // A browser without WebGPU, or without OffscreenCanvas, gets an explanation
  // and advice instead of a blank page.
  for(const [reason,heading,init] of [
    ['webgpu',/WebGPU required/i,()=>{delete Navigator.prototype.gpu}],
    ['offscreen',/Browser update needed/i,()=>{delete HTMLCanvasElement.prototype.transferControlToOffscreen}]]){
    fs.writeFileSync(path.join(app,'fixture.json'),JSON.stringify(game))
    const page=await browser.newPage({viewport:{width:390,height:844},hasTouch:true,deviceScaleFactor:1})
    const errors=observe(page)
    try{
      await page.addInitScript(init)
      await page.goto(server.url)
      await page.waitForSelector('body[data-phase=failure]',{timeout:4200})
      assert.equal(await page.getAttribute('body','data-reason'),reason)
      const text=await page.locator('body').innerText()
      assert.match(text,heading)
      assert.match(text,/Chrome|Safari/)
      await page.screenshot({path:path.join(out,'unsupported-'+reason+'.png')})
      assert.deepEqual(errors,[])
      console.log('PASS unsupported',reason)
    }finally{await page.close()}
  }
}finally{await browser?.close();await server.close()}
