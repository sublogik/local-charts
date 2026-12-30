/* For processors that few phones have and the Go library is not built for. The app then says that
 * Tailscale is not available, and the PC is reached on the home network only. */
#include <jni.h>

JNIEXPORT jboolean JNICALL Java_com_sublogik_localcharts_link_tailnet_Native_available(JNIEnv *env, jclass type) {
    (void)env;
    (void)type;
    return JNI_FALSE;
}
