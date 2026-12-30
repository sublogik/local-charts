//go:build android

package main

/*
#include <jni.h>
#include <stdlib.h>
static const char* text(JNIEnv* e, jstring s) { return (*e)->GetStringUTFChars(e, s, 0); }
static void done(JNIEnv* e, jstring s, const char* c) { (*e)->ReleaseStringUTFChars(e, s, c); }
static jstring string(JNIEnv* e, const char* c) { return (*e)->NewStringUTF(e, c); }
static jint length(JNIEnv* e, jbyteArray a) { return (*e)->GetArrayLength(e, a); }
static void from(JNIEnv* e, jbyteArray a, jint o, jint n, void* p) { (*e)->GetByteArrayRegion(e, a, o, n, (jbyte*)p); }
static void to(JNIEnv* e, jbyteArray a, jint o, jint n, void* p) { (*e)->SetByteArrayRegion(e, a, o, n, (const jbyte*)p); }
*/
import "C"

import "unsafe"

// The other side is com.sublogik.localcharts.link.tailnet.Native.

func text(env *C.JNIEnv, s C.jstring) string {
	c := C.text(env, s)
	defer C.done(env, s, c)
	return C.GoString(c)
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_available
func Java_com_sublogik_localcharts_link_tailnet_Native_available(*C.JNIEnv, C.jclass) C.jboolean {
	return 1
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_setNetwork
func Java_com_sublogik_localcharts_link_tailnet_Native_setNetwork(env *C.JNIEnv, _ C.jclass, list, main, gateway C.jstring) {
	setNetwork(text(env, list), text(env, main), text(env, gateway))
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_start
func Java_com_sublogik_localcharts_link_tailnet_Native_start(env *C.JNIEnv, _ C.jclass, control, dir, host C.jstring, key C.jbyteArray) C.jint {
	secret := make([]byte, 32)
	defer clear(secret)
	if C.length(env, key) != 32 {
		return locked
	}
	C.from(env, key, 0, 32, unsafe.Pointer(&secret[0]))
	return C.jint(start(text(env, control), text(env, dir), text(env, host), secret))
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_nextEvent
func Java_com_sublogik_localcharts_link_tailnet_Native_nextEvent(env *C.JNIEnv, _ C.jclass) C.jstring {
	event := C.CString(nextEvent())
	defer C.free(unsafe.Pointer(event))
	return C.string(env, event)
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_login
func Java_com_sublogik_localcharts_link_tailnet_Native_login(*C.JNIEnv, C.jclass) C.jint {
	return C.jint(login())
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_logout
func Java_com_sublogik_localcharts_link_tailnet_Native_logout(*C.JNIEnv, C.jclass) C.jint {
	return C.jint(logout())
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_stop
func Java_com_sublogik_localcharts_link_tailnet_Native_stop(*C.JNIEnv, C.jclass) { stop() }

//export Java_com_sublogik_localcharts_link_tailnet_Native_open
func Java_com_sublogik_localcharts_link_tailnet_Native_open(env *C.JNIEnv, _ C.jclass, ip C.jstring, port, ms C.jint) C.jlong {
	return C.jlong(open(text(env, ip), int(port), int(ms)))
}

// read waits for bytes. -1 is the end.
//
//export Java_com_sublogik_localcharts_link_tailnet_Native_read
func Java_com_sublogik_localcharts_link_tailnet_Native_read(env *C.JNIEnv, _ C.jclass, id C.jlong, into C.jbyteArray, at, size C.jint) C.jint {
	conn := stream(int64(id))
	if conn == nil || size <= 0 {
		return -1
	}
	buffer := make([]byte, min(int(size), 64<<10))
	n, _ := conn.Read(buffer)
	if n <= 0 {
		return -1
	}
	C.to(env, into, at, C.jint(n), unsafe.Pointer(&buffer[0]))
	return C.jint(n)
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_write
func Java_com_sublogik_localcharts_link_tailnet_Native_write(env *C.JNIEnv, _ C.jclass, id C.jlong, bytes C.jbyteArray, at, size C.jint) C.jboolean {
	conn := stream(int64(id))
	if conn == nil {
		return 0
	}
	if size <= 0 {
		return 1
	}
	buffer := make([]byte, int(size))
	C.from(env, bytes, at, size, unsafe.Pointer(&buffer[0]))
	if _, err := conn.Write(buffer); err != nil {
		return 0
	}
	return 1
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_close
func Java_com_sublogik_localcharts_link_tailnet_Native_close(env *C.JNIEnv, _ C.jclass, id C.jlong) {
	closeStream(int64(id))
}

//export Java_com_sublogik_localcharts_link_tailnet_Native_dropStreams
func Java_com_sublogik_localcharts_link_tailnet_Native_dropStreams(*C.JNIEnv, C.jclass) {
	dropStreams()
}
