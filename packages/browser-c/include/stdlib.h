#pragma once
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
int abs(int number);
double atof(const char *text);
int atoi(const char *text);
void *malloc(size_t size);
void free(void *memory);
void qsort(void *items, size_t count, size_t size, int (*compare)(const void *, const void *));
#ifdef __cplusplus
}
#endif
