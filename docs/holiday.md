# For Sjims: what to test after the holiday

In order; each is a few minutes on the test server. Weld is on the branch `holiday`; nothing is merged or released.
Weld Client: `weld-client/build/libs/weld-client-0.1.9.jar` (branch `holiday` there too).

| # | Step | Try | Should happen |
|---|---|---|---|
| 1 | 9f-2 | Put rubies in the Ruby Polisher, press Polish, close the screen, wait 5 seconds, open it | One polished ruby; it worked while closed |
| 2 | 9f-2 | Press Polish and take the ruby out halfway | The bar goes back to empty, no polished ruby |
| 3 | 9f-2 | Two players look at the same polisher | Same items and bar for both, normal speed |
| 4 | 9f-2 | A comparator beside a polisher with items | It gives a signal, stronger with more in it |
| 5 | 9f-3 | Tests 1 to 4 with Example Gems as a package (`WELD_PACKAGE_INSTEAD`) | The same |

## Decided by Claude meanwhile (easy to change)

- Example Gems' polisher polishes one ruby per press, as the design has it.
