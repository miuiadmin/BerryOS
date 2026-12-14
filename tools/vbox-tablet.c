/* Build with the matching Oracle VirtualBox SDK, not guest additions:
 * sdk=/path/to/sdk/bindings/c
 * cc -I"$sdk/include" -I"$sdk/glue" tools/vbox-tablet.c \
 *    "$sdk/glue/VBoxCAPIGlue.c" -o out/vbox-tablet
 * The Python witness supplies an isolated VBOX_USER_HOME and a fresh VM ID.
 */
#include "VBoxCAPIGlue.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define TRY(x) do { HRESULT rc = (x); if (FAILED(rc)) { \
    fprintf(stderr, "%s: %x\n", #x, (unsigned)rc); goto done; } } while (0)

int main(int argc, char **argv) {
    IVirtualBoxClient *client = NULL;
    IVirtualBox *box = NULL;
    ISession *session = NULL;
    IMachine *machine = NULL;
    IConsole *console = NULL;
    IMouse *mouse = NULL;
    PRUnichar *id = NULL;
    PRBool absolute = 0;
    int locked = 0, result = 1;
    if (argc != 5 || !getenv("VBOX_USER_HOME") || strlen(argv[1]) != 36) return 2;
    int x = atoi(argv[2]), y = atoi(argv[3]);
    if (x < 1 || x > 800 || y < 1 || y > 600) return 2;
    if (strcmp(argv[4], "click") && strcmp(argv[4], "sweep")) return 2;
    if (VBoxCGlueInit()) {
        fprintf(stderr, "%s\n", g_szVBoxErrMsg);
        return 1;
    }
    TRY(g_pVBoxFuncs->pfnClientInitialize(NULL, &client));
    TRY(IVirtualBoxClient_GetVirtualBox(client, &box));
    TRY(IVirtualBoxClient_GetSession(client, &session));
    g_pVBoxFuncs->pfnUtf8ToUtf16(argv[1], &id);
    if (!id) goto done;
    TRY(IVirtualBox_FindMachine(box, id, &machine));
    TRY(IMachine_LockMachine(machine, session, LockType_Shared));
    locked = 1;
    TRY(ISession_GetConsole(session, &console));
    TRY(IConsole_GetMouse(console, &mouse));
    TRY(IMouse_GetAbsoluteSupported(mouse, &absolute));
    if (!absolute) { fprintf(stderr, "No absolute pointer\n"); goto done; }
    if (!strcmp(argv[4], "sweep")) {
        /* Distinct hover reports; never hit a button during the sweep. */
        for (int i = 0; i < 350; ++i) {
            TRY(IMouse_PutMouseEventAbsolute(mouse, 50 + 2*i, y, 0, 0, 0));
            usleep(24000);
        }
    } else {
        TRY(IMouse_PutMouseEventAbsolute(mouse, x, y, 0, 0, 0));
        usleep(170000);
        TRY(IMouse_PutMouseEventAbsolute(mouse, x, y, 0, 0, 1));
        usleep(95000);
        TRY(IMouse_PutMouseEventAbsolute(mouse, x, y, 0, 0, 0));
        usleep(150000);
    }
    printf("IMouse absolute %s %d,%d\n", argv[4], x, y);
    result = 0;
done:
    if (id) g_pVBoxFuncs->pfnUtf16Free(id);
    if (mouse) IMouse_Release(mouse);
    if (console) IConsole_Release(console);
    if (locked) ISession_UnlockMachine(session);
    if (machine) IMachine_Release(machine);
    if (session) ISession_Release(session);
    if (box) IVirtualBox_Release(box);
    if (client) IVirtualBoxClient_Release(client);
    g_pVBoxFuncs->pfnClientUninitialize();
    VBoxCGlueTerm();
    return result;
}
