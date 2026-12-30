#include <jni.h>
#include <stdlib.h>
#include <string.h>
JNIEXPORT jlong JNICALL Java_dev_unityprofiler_probe_Probe_allocate(JNIEnv *env, jclass cls, jint size) {
    void *ptr = malloc(size);
    if (ptr) memset(ptr, 1, size);
    return (jlong)ptr;
}
JNIEXPORT void JNICALL Java_dev_unityprofiler_probe_Probe_release(JNIEnv *env, jclass cls, jlong ptr) {
    free((void*)ptr);
}
JNIEXPORT void JNICALL Java_dev_unityprofiler_probe_Probe_touch(JNIEnv *env, jclass cls, jlong ptr, jint n) {
    memset((void*)ptr, 1, n);
}
