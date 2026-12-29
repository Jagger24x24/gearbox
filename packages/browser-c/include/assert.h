#pragma once
#ifdef __cplusplus
extern "C"
#endif
__attribute__((noreturn)) void browser_assert(const char *claim, const char *file, int line);
#define assert(claim) ((claim) ? (void)0 : browser_assert(#claim, __FILE__, __LINE__))
