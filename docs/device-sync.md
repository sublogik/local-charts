# Use Local Charts across devices

A Windows laptop and an Android phone can each open charts with the main PC switched off. [Install the Windows app](https://github.com/sublogik/local-charts/releases/latest) or [build the Android app](../android/README.md#build-from-source) for the device you want to use. Both can start with an empty workspace. Sync is optional and off until you pair.

**To use live prices away from home**, choose a feed available on that device. A watchlist carries the identity of each listing. It does not carry broker credentials or market data rights. IBKR still needs an active TWS or IB Gateway connection. On the laptop, you can run and sign in to Gateway locally. Keep the broker socket off the public internet. On Android you can use Yahoo Finance or Binance spot directly, subject to availability. Yahoo Finance data may be delayed. If a listing needs another feed, the phone offers a choice. Opening a different feed leaves the original listing intact.

## Pick one storage location

| If you have | On Windows | On Android |
| --- | --- | --- |
| OneDrive or Google Drive on both computers | Select that name and choose a dedicated, locally mirrored folder | Use **Synced folder** if your file provider can mirror, create and rename files |
| Another file sync tool | Choose **Synced folder** and select the local copy | Choose **Synced folder** and grant access to the same mirrored copy |
| Your own Cloudflare account | Deploy the [private Worker](../services/workspace/README.md) and choose **Cloudflare Workers** | Choose **Private server** |
| An always-on host | Run the [workspace server](../services/workspace/README.md) and choose **Own server** | Choose **Private server** |

For two Windows computers, a new folder in an existing drive is the shortest setup. Make the folder available offline on both computers. Give it a name such as `Charts`. Keep your actual Local Charts profile outside it. The desktop folder options use the installed software for that drive. There is no separate cloud sign-in in the app.

For Android, some cloud apps only offer individual documents in the system picker. If **Use this folder** is unavailable or the provider cannot rename a file, use a folder that a sync app mirrors onto your phone or a private server. For server connections enter just the HTTPS origin, such as `https://charts.example.org`, and the server token on each device. Keep the server online independently of the main PC. Storage and hosting providers may charge for usage.

## Pair two devices

1. On the device with your charts, go to **Settings → Device sync → Set up here**. Choose storage. On Windows click **Create workspace**. On Android tap **Check workspace**.
2. Review the data. On Windows choose **Watchlists**, **Layouts and drawings** and **Templates** individually. Click **Start syncing**. On Android tap **Merge and sync**. Wait for the first sync and, if applicable, the folder upload to finish.
3. Choose **Copy pairing code**. Transfer this code privately to the next device. Keep a separate copy in a password manager. The code unlocks the shared data. Never post it, include it in a screenshot or store it next to the sync files.
4. On the other device, open **Settings → Device sync → Join existing**. Use the same storage, paste the complete code beginning with `LC1-`, then choose **Check workspace**. Only the first device should create a workspace.
5. Check the counts before you choose **Merge and sync**. On a computer, review the categories again. To test, star a symbol, choose **Sync now**, let the folder update if needed, and sync the second device. After the first upload each device can work separately.

<img src="images/device-sync.png" width="416" alt="Review of two computers before merging three local watchlists and two layouts with a shared workspace. Templates remain off.">

## What travels

| Data | Paired Windows computers | Android |
| --- | --- | --- |
| Favorites | Add and remove symbols | Add and remove symbols, including a selection |
| Other watchlists | Edit lists | Browse a list and copy selected symbols to Favorites |
| Saved layouts | Open and edit saved layouts, including drawings | Preview supported symbols, intervals and sessions in the phone's grid. Save a phone-only copy to edit |
| Templates | Chart and drawing templates, app and editor themes | Desktop templates stay on the desktop |
| Broker connections, API keys, alert rules, portfolios, paper accounts, script library, candle cache and open window positions | Local | Local or unavailable |

Save a named desktop layout for use on another device. The phone uses its own chart renderer. It skips desktop-only drawings, images, portfolio cards and Pine studies. Saved layouts can contain images and indicator source even when the separate script library stays local. Review anything sensitive before pairing. The phone also has [its own chart and layout controls](../android/README.md).

## Offline use and recovery

- **Close the app or switch devices.** On Windows, changes made within a minute of an upload are sent together, and closing the app tries to send what is left. It waits at most four seconds for that, and not at all without a network. What was not sent goes the next time the app is open. Use **Sync now** and wait for the status to update before powering off. A folder sync tool can still be uploading after Local Charts finishes writing. Android sync runs while the app is in use. Leaving the app lets an upload that has begun finish and stops everything else. Opening it again does the rest.
- **Lose the network.** Your local copy stays usable. A device can show previously saved bars with their data status. Fresh chart prices and other devices' edits require connectivity. Open the app again after reconnecting.
- **Edit at the same time.** The apps combine watchlist changes against the last shared state. A desktop layout edited independently can appear twice so you can review both. A layout deleted on one computer and changed or drawn on elsewhere comes back with its drawings. Check any proposed removals before confirming.
- **See a missing file or failed check.** Confirm the storage location, let the folder finish syncing, update both apps and try **Sync now**. Keep all the `.lcj` files intact. Renaming or deleting one can prevent later changes from being read. Extra copies a cloud app makes, such as `… (1).lcj`, are ignored.
- **See "This storage holds a different workspace".** Another pairing code already uses that folder or server. On a second device choose **Join existing** and paste the code from the first. For a separate workspace, pick another folder or server.
- **Stop sharing.** Use **Pause sync** to stop transfers temporarily. **Remove pairing** disconnects that device and leaves local data and shared files in place. If you join the same workspace again on Windows, it is as if the computer had been offline: what you changed or deleted meanwhile is sent, and what was only deleted elsewhere goes here too. A phone remembers nothing after you remove its pairing. When it joins again, its favorites are added to the shared ones, so a symbol removed on one side meanwhile can return. Something you changed here stays, even if it was deleted elsewhere. Drawing on a layout counts as changing it. Removing a symbol from Favorites while connected is a synced change.
- **Lose a code or device.** Copy the code from another paired device if available. The developers cannot recover it. To revoke access, restrict storage access, change any server token, and start a fresh workspace with a new code and a new folder, or [a new database or Worker](../services/workspace/README.md#look-after-it). Disconnect all old devices before retiring the old storage.
- **Reach a limit.** Keep an independent backup. The encrypted history is append-only. The Windows app warns you when it is 80% full. A workspace can hold up to 128 MiB, 10,000 files and 100,000 changes, with a 1,500,000-byte file limit. Use a new workspace after the devices agree on a current copy. Removing just the oldest files would break the history.

[Privacy and verification](privacy.md) · [Android setup](../android/README.md) · [Server guide](../services/workspace/README.md)
