import pwd, subprocess, sys, time
def sh(*a):
    r=subprocess.run(a,capture_output=True,text=True); return (r.returncode,(r.stdout+r.stderr).strip()[:300])
def inproc(n):
    try: return pwd.getpwnam(n).pw_uid
    except KeyError: return None
def byid(i):
    try: return pwd.getpwuid(i).pw_name
    except KeyError: return None
def fresh(n):
    return sh(sys.executable,'-c',f"import pwd\ntry: print(pwd.getpwnam('{n}').pw_uid)\nexcept KeyError: print(None)")[1]
def listed(n): return any(l.split()[0]==n for l in sh('dscl','.','-list','/Users')[1:][0].split('\n') if l) if False else sh('dscl','.','-read','/Users/'+n,'UniqueID')
def show(t,n,i): print(f"{t:28} inproc={inproc(n)} byid={byid(i)} fresh={fresh(n)} id={sh('id',n)} dscl={listed(n)} search={sh('dscl','/Search','-read','/Users/'+n,'UniqueID')} cache={sh('dscacheutil','-q','user','-a','name',n)[1]!r}",flush=True)
def make(n,i,look):
    u='/Users/'+n
    for a in [[],['UniqueID',str(i)],['PrimaryGroupID',str(i)],['NFSHomeDirectory','/var/empty'],['UserShell','/usr/bin/false'],['Password','*'],['IsHidden','1']]:
        sh('dscl','.','-create',u,*a)
    if look: show('made',n,i)
for n,i,look,after in [('_probe-a',470,True,'nothing'),('_probe-b',471,False,'nothing'),('_probe-c',472,True,'flush'),('_probe-d',473,True,'hup'),('_probe-e',474,True,'kill')]:
    print('=====',n,'looked up before:',look,'after:',after)
    make(n,i,look)
    print('delete',sh('dscl','.','-delete','/Users/'+n))
    show('deleted',n,i)
    if after=='flush': print(sh('dscacheutil','-flushcache'))
    if after=='hup': print(sh('killall','-HUP','opendirectoryd'))
    if after=='kill': print(sh('killall','opendirectoryd'))
    for s in ([1,4] if after!='nothing' else [1,30]):
        time.sleep(s); show(f'+{s}s',n,i)
