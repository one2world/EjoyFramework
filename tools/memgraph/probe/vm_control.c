#define _GNU_SOURCE
#include <sys/mman.h>
#include <stdlib.h>
#include <stdio.h>
#include <unistd.h>
#include <fcntl.h>
#include <assert.h>
#include <string.h>

// A single private reservation, guard pages and an exclusively owned scratch file.
static void check(const char *name, char *p, int expect) {
    FILE *f=fopen("/proc/self/smaps","r");
    assert(f);
    char line[1024]; unsigned long lo,hi; int hit=0,pss=-1,rss=-1;
    while(fgets(line,sizeof line,f)){
        if(sscanf(line,"%lx-%lx",&lo,&hi)==2){
            hit=lo<=(unsigned long)p && (unsigned long)p<hi;
            if(hit)printf("%s %s",name,line);
        }else if(hit){
            if(sscanf(line,"Rss: %d",&rss)==1)printf("%s",line);
            if(sscanf(line,"Pss: %d",&pss)==1)printf("%s",line);
        }
    }
    fclose(f);
    printf("check %s %p %d %d\n",name,p,pss,rss);
    assert(pss==expect && rss==expect);
}
int main(void){
    assert(sysconf(_SC_PAGESIZE)==4096);
    setbuf(stdout,NULL);
    printf("pid %d\n",getpid());
    // Wait for the test observer, never run an unobserved trial.
    int attached=0;
    for(int i=0;i<400&&!attached;i++){
        FILE *f=fopen("/proc/self/status","r");char buf[256];
        while(fgets(buf,sizeof buf,f))if(sscanf(buf,"TracerPid: %d",&attached)==1)break;
        fclose(f);usleep(10000);
    }
    assert(attached);
    char file[]="code_cache/vm_ctrlXXXXXX";
    int fd=mkstemp(file);assert(fd>=0);unlink(file);
    assert(!ftruncate(fd,4096));
    char *base=mmap(NULL,65536,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
    assert(base!=MAP_FAILED);
    char *p=base+4096;
    check("reserve",p,0);
    assert(!mprotect(p,8192,PROT_READ|PROT_WRITE));check("protect",p,0);
    *(volatile char*)p=7;check("touch",p,4);
    assert(mprotect(p+1,4096,PROT_NONE)==-1);check("failed",p,4);
    assert(!madvise(p,8192,MADV_DONTNEED));check("discard",p,0);
    *(volatile char*)p=8;
    assert(mmap(p,4096,PROT_READ|PROT_WRITE,MAP_FIXED|MAP_SHARED,fd,0)==p);
    check("replace",p,0); *(volatile char*)p=9; check("file",p,4);
    char *q=p+32768;
    assert(mremap(p,4096,4096,MREMAP_FIXED|MREMAP_MAYMOVE,q)==q);
    check("moved",q,4);check("old",p,-1);
    assert(!munmap(q,4096));check("release",q,-1);
    // Exit reclaims guard pages and any remaining reservation.
    close(fd); puts("PASS");return 0;
}
