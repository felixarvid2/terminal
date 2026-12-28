"""How fast the whole program is, in a window on DISPLAY: how long it takes to
start, what a picture costs, cat of a large file, and memory.

  DISPLAY=:77 python3 tests/speed.py target/release/ai-terminal LARGE_FILE [cpu|vulkan|gl]

src/bench.rs measures the parts. To compare two versions, run both on the same
computer with nothing else going on."""
import os,subprocess,sys,time,re,tempfile,statistics as st
exe=os.path.abspath(sys.argv[1]); big=sys.argv[2]
tmp=tempfile.mkdtemp()
if len(sys.argv)>3:
    os.mkdir(tmp+"/ai-terminal"); open(tmp+"/ai-terminal/config.toml","w").write(f'[gpu]\napi = "{sys.argv[3]}"\n')
env=dict(os.environ,HOME=tmp,XDG_CONFIG_HOME=tmp,LC_ALL="C.UTF-8",AI_TERMINAL_TRACE="1",WINIT_X11_SCALE_FACTOR="1.25",AI_ACP_SECRET="x")
def run(script,wait=60):
    mark=tmp+"/mark"; done=tmp+"/done"
    for f in(mark,done):
        if os.path.exists(f):os.remove(f)
    err=open(tmp+"/err","w+")
    t=time.time()
    p=subprocess.Popen([exe,"-e","sh","-c",f"date +%s.%N > {mark}.t; mv {mark}.t {mark}; {script}; touch {done}; sleep .5"],env=env,stderr=err)
    while not os.path.exists(mark):time.sleep(.001)
    started=float(open(mark).read())-t
    rss=0
    while p.poll() is None and not os.path.exists(done) and time.time()-t<wait: time.sleep(.01)
    try: rss=int(re.search(r"VmRSS:\s+(\d+)",open(f"/proc/{p.pid}/status").read())[1])//1024
    except Exception: pass
    cpu=None
    try:
        f=open(f"/proc/{p.pid}/stat").read().rsplit(")",1)[1].split(); cpu=(int(f[11])+int(f[12]))*10
    except Exception: pass
    p.wait(); err.seek(0)
    frames=[(int(a),int(b)) for a,b in re.findall(r"frame: (\d+) us to build, (\d+) us to send",err.read())]
    return started*1000,rss,frames,cpu
s=[run("sleep .2")[0] for _ in range(7)]
print("start until the program runs   %.0f ms (median of 7)"%st.median(s))
def show(name,r):
    f=r[2][5:] or r[2]
    print("%-30s %4d frames, build %6.0f us, send %6.0f us (median), process CPU %s ms, RSS %d MB"%(name,len(r[2]),st.median(a for a,b in f),st.median(b for a,b in f),r[3],r[1]))
show("one character at a time",run("seq 1 40 | awk '{printf \"%s x y z \\033[3%dm colour\\033[0m some more text\\n\",$1,$1%8}'; for i in $(seq 150); do printf x; sleep .01; done"))
show("a line at a time",run("head -c 9000 "+big+"; for i in $(seq 150); do echo line $i of text that goes on a while; sleep .01; done"))
t=time.time(); r=run("t0=$(date +%s%N); cat "+big+"; echo $(( ($(date +%s%N)-t0)/1000000 )) > "+tmp+"/cat")
show("cat",r); print("cat took %s ms"%open(tmp+"/cat").read().strip())
