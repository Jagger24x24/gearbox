#pragma once
#include <stdarg.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct FILE FILE;
#define stdout ((FILE *)0)
int fflush(FILE *file);
int printf(const char *format, ...);
int sprintf(char *to, const char *format, ...);
int snprintf(char *to, size_t space, const char *format, ...);
int vsnprintf(char *to, size_t space, const char *format, va_list values);
int sscanf(const char *text, const char *format, ...);
#ifdef __cplusplus
}
#endif
