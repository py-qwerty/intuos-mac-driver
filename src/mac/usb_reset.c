// "Desenchufar y volver a enchufar" la tableta por software: pide a macOS que
// vuelva a enumerar el dispositivo USB. Queda exactamente como recién
// enchufada (modo de fábrica). No necesita permisos de administrador.
//
// Está en C porque la API de IOKit para USB (IOUSBLib) es de tipo COM, muy
// incómoda de llamar desde Rust.
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <IOKit/IOCFPlugIn.h>
#include <IOKit/usb/IOUSBLib.h>

// Devuelve 0 si ha ido bien; otro número = código de error de IOKit.
int intuos_usb_reenumerate(int vid, int pid) {
    CFMutableDictionaryRef m = IOServiceMatching("IOUSBHostDevice");
    if (!m) return -1;
    CFNumberRef v = CFNumberCreate(NULL, kCFNumberIntType, &vid);
    CFNumberRef p = CFNumberCreate(NULL, kCFNumberIntType, &pid);
    CFDictionarySetValue(m, CFSTR("idVendor"), v);
    CFDictionarySetValue(m, CFSTR("idProduct"), p);
    CFRelease(v);
    CFRelease(p);
    io_service_t s = IOServiceGetMatchingService(kIOMainPortDefault, m); // consume m
    if (!s) return -2;
    IOCFPlugInInterface **plug = NULL;
    SInt32 score;
    kern_return_t kr = IOCreatePlugInInterfaceForService(s, kIOUSBDeviceUserClientTypeID, kIOCFPlugInInterfaceID, &plug, &score);
    IOObjectRelease(s);
    if (kr || !plug) return kr ? kr : -3;
    IOUSBDeviceInterface650 **dev = NULL;
    (*plug)->QueryInterface(plug, CFUUIDGetUUIDBytes(kIOUSBDeviceInterfaceID650), (LPVOID *)&dev);
    IODestroyPlugInInterface(plug);
    if (!dev) return -4;
    kern_return_t open = (*dev)->USBDeviceOpen(dev);
    kr = (*dev)->USBDeviceReEnumerate(dev, 0);
    if (open == 0) (*dev)->USBDeviceClose(dev);
    (*dev)->Release(dev);
    return kr;
}
