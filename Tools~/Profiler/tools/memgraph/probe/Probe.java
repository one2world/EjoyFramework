package dev.unityprofiler.probe;

import android.app.Instrumentation;
import android.os.*;
import android.opengl.*;
import android.system.*;
import java.io.*;
import java.nio.file.*;
import java.time.Instant;
import org.json.*;
import static android.opengl.EGL14.*;
import static android.opengl.GLES20.*;

public final class Probe extends Instrumentation {
    static native long allocate(int n);
    static native void touch(long p,int size);
    static native void release(long p);
    static final int N = 2*1024*1024;
    final JSONArray events=new JSONArray(), points=new JSONArray();
    File dir;
    String token;
    public void onCreate(Bundle args) { token=args.getString("token"); start(); }
    String read(String name) throws Exception {
        try(BufferedReader in=new BufferedReader(new FileReader("/proc/self/"+name))) {
            StringBuilder s=new StringBuilder();
            for(String line;(line=in.readLine())!=null;) s.append(line).append('\n');
            return s.toString();
        }
    }
    void point(String name) throws Exception {
        long begin=SystemClock.elapsedRealtimeNanos();
        String at=Instant.now().toString(), text=read("smaps");
        long finish=SystemClock.elapsedRealtimeNanos();
        Debug.MemoryInfo mem=new Debug.MemoryInfo();
        Debug.getMemoryInfo(mem);
        JSONObject stats=new JSONObject(mem.getMemoryStats());
        points.put(new JSONObject().put("stats",stats).put("id",name).put("captured",at).put("begin",begin)
            .put("end",finish).put("seq",events.length()).put("smaps",text));
    }
    void event(String op,String kind,long addr,long bytes,long inode) throws Exception {
        JSONArray frames=new JSONArray();
        for(StackTraceElement f:new Throwable().getStackTrace())
            if(f.getClassName().equals(Probe.class.getName()) && !f.getMethodName().equals("event"))
                frames.put(new JSONObject().put("symbol",f.getMethodName()).put("line",f.getLineNumber()));
        events.put(new JSONObject().put("op",op).put("kind",kind).put("addr",addr)
            .put("bytes",bytes).put("inode",inode).put("frames",frames)
            .put("ts",SystemClock.elapsedRealtimeNanos()));
    }
    void check(boolean ok) { if(!ok) throw new IllegalStateException("probe operation failed"); }
    long heap() throws Exception {
        long p=allocate(N); check(p!=0); event("add","requested",p,N,0); return p;
    }
    long map(FileDescriptor fd,long inode) throws Exception {
        long p=Os.mmap(0,N,OsConstants.PROT_READ|OsConstants.PROT_WRITE,
            fd==null?OsConstants.MAP_PRIVATE|OsConstants.MAP_ANONYMOUS:OsConstants.MAP_SHARED,fd,0);
        event("add",fd==null?"anon":"file",p,N,inode);return p;
    }
    void gpu() throws Exception {
        EGLDisplay d=eglGetDisplay(EGL_DEFAULT_DISPLAY);
        check(eglInitialize(d,new int[2],0,new int[2],0));
        EGLConfig[] configs=new EGLConfig[1];
        check(eglChooseConfig(d,new int[]{EGL_SURFACE_TYPE,EGL_PBUFFER_BIT,EGL_RENDERABLE_TYPE,EGL_OPENGL_ES2_BIT,EGL_NONE},0,configs,0,1,new int[1],0));
        EGLContext ctx=eglCreateContext(d,configs[0],EGL_NO_CONTEXT,new int[]{EGL_CONTEXT_CLIENT_VERSION,2,EGL_NONE},0);
        EGLSurface surf=eglCreatePbufferSurface(d,configs[0],new int[]{EGL_WIDTH,1,EGL_HEIGHT,1,EGL_NONE},0);
        check(eglMakeCurrent(d,surf,surf,ctx));
        int[] t=new int[1];glGenTextures(1,t,0);glBindTexture(GL_TEXTURE_2D,t[0]);
        glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,1024,1024,0,GL_RGBA,GL_UNSIGNED_BYTE,null);
        int[] fb=new int[1];glGenFramebuffers(1,fb,0);glBindFramebuffer(GL_FRAMEBUFFER,fb[0]);
        glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,t[0],0);
        check(glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE);
        glClearColor(1,0,0,1);glClear(GL_COLOR_BUFFER_BIT);glFinish();check(glGetError()==GL_NO_ERROR);
        event("add","gpu",t[0],4194304,0);point("texture");
        glDeleteFramebuffers(1,fb,0);glDeleteTextures(1,t,0);glFinish();
        check(!glIsTexture(t[0]) && glGetError()==GL_NO_ERROR);
        event("remove","gpu",t[0],4194304,0);point("texture_deleted");
        eglMakeCurrent(d,EGL_NO_SURFACE,EGL_NO_SURFACE,EGL_NO_CONTEXT);
        eglDestroySurface(d,surf);eglDestroyContext(d,ctx);eglTerminate(d);
    }
    public void onStart(){
        Bundle result=new Bundle();
        try {
            dir=getTargetContext().getFilesDir();
            String stat=read("stat");
            point("baseline");
            System.loadLibrary("probe");
            File f=new File(dir,"pages.bin");
            try(RandomAccessFile data=new RandomAccessFile(f,"rw")){
                data.setLength(N);
                long inode=Os.fstat(data.getFD()).st_ino;
                long h=heap(),a=map(null,0),b=map(data.getFD(),inode);
                point("mapped");
                for(long p:new long[]{a,b}) {
                    touch(p,N);
                }
                point("touched");gpu();
                Os.munmap(a,N);event("remove","anon",a,N,0);
                Os.munmap(b,N);event("remove","file",b,N,inode);
                release(h);event("remove","requested",h,N,0);
                point("released");
            } finally { f.delete(); }
            JSONObject report=new JSONObject().put("format","up.dev.checkpoints.v1")
              .put("package",getTargetContext().getPackageName()).put("pid",android.os.Process.myPid())
              .put("process_start_ticks",Long.parseLong(stat.substring(stat.lastIndexOf(')')+2).split(" ")[19]))
              .put("model",Build.MODEL).put("session",token).put("events",events).put("points",points);
            try(FileWriter w=new FileWriter(new File(dir,"up-checkpoints.json"))){ w.write(report.toString()); }
            result.putString("ok",token);finish(-1,result);
        } catch(Exception e){result.putString("error",e.toString());finish(0,result);}
    }
}
