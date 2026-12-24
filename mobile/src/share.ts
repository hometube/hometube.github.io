// Sharing songs and playlists between phones as minimal .ht files.
// Sender: the server builds the archive (GET /api/share), it's downloaded
// resumably, then handed to the system share sheet (Nearby Share, Bluetooth,
// messaging apps, ...). Receiver: settings/import.tsx routes hometube-share-*.ht
// files to /api/import/share, which re-homes the rows onto the receiver's
// current user so the playlist shows in their library.
import * as Sharing from "expo-sharing";
import { getProvider } from "@/api";

let busy = false;

function slug(name: string | null | undefined): string {
  return (
    String(name ?? "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40) || "share"
  );
}

async function shareFile(
  query: Record<string, string | number>,
  fileName: string,
  dialogTitle: string
): Promise<void> {
  if (busy) throw new Error("Already sharing — one moment…");
  busy = true;
  try {
    const provider = await getProvider();
    if (provider.type !== "server") {
      throw new Error(
        "Sharing songs and playlists requires server mode — connect to your HomeTube server in Settings."
      );
    }
    const filePath = await provider.exportShare(query, fileName);
    if (!(await Sharing.isAvailableAsync())) {
      throw new Error("This device can't share files.");
    }
    await Sharing.shareAsync(filePath, {
      mimeType: "application/zip",
      dialogTitle,
      UTI: "public.zip-archive",
    });
  } finally {
    busy = false;
  }
}

/** Share one song as a .ht (metadata + the file when the server has it). */
export async function shareSong(song: {
  id: number;
  title?: string | null;
}): Promise<void> {
  await shareFile(
    { music_id: song.id },
    `hometube-share-${slug(song.title || "song")}.ht`,
    `Share ${song.title || "song"}`
  );
}

/** Share a whole music/podcast playlist as a .ht. */
export async function sharePlaylist(playlist: {
  id: number;
  name: string;
}): Promise<void> {
  await shareFile(
    { playlist_id: playlist.id },
    `hometube-share-${slug(playlist.name)}.ht`,
    `Share ${playlist.name}`
  );
}