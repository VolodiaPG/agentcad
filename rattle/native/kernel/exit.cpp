// OpenCascade's global objects refer to each other, and in one library they are destroyed in an order that crashes at
// exit. The process ends then anyway, so this library registers no destructors for its globals.
extern "C" __attribute__((visibility("hidden"))) int __cxa_atexit(void (*)(void*), void*, void*) { return 0; }
