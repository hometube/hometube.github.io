import { create } from "zustand";
import { API } from "../api";
import type { Music, Playlist } from "../types";

interface LibraryState {
  music: Music[];
  playlists: Playlist[];
  isLoading: boolean;
  error: string | null;
  // Separate cache guards per resource: one shared flag let loadMusic and
  // loadPlaylists skip each other (whoever finished first blocked the other).
  loadedMusicForUserId: number | null;
  loadedPlaylistsForUserId: number | null;

  loadMusic: (userId: number, force?: boolean) => Promise<void>;
  loadPlaylists: (userId: number, force?: boolean) => Promise<void>;
  addToPlaylist: (playlistId: number, song: Music) => Promise<void>;
  setSongDownloaded: (songId: number, downloaded?: boolean) => void;
  setSongsDownloaded: (ids: number[]) => void;
}

export const useLibraryStore = create<LibraryState>((set, get) => ({
  music: [],
  playlists: [],
  isLoading: false,
  error: null,
  loadedMusicForUserId: null,
  loadedPlaylistsForUserId: null,

  loadMusic: async (userId, force) => {
    if (!force && get().loadedMusicForUserId === userId) return;
    set({ isLoading: true, error: null });
    try {
      const music = await API.get("/music", { user_id: userId, kind: "music" });
      set({ music: music as Music[], loadedMusicForUserId: userId });
    } catch (err: any) {
      set({ error: err.message });
    } finally {
      set({ isLoading: false });
    }
  },

  loadPlaylists: async (userId, force) => {
    if (!force && get().loadedPlaylistsForUserId === userId) return;
    set({ isLoading: true, error: null });
    try {
      const playlists = await API.get("/playlists", {
        user_id: userId,
        kind: "music",
      });
      set({ playlists: playlists as Playlist[], loadedPlaylistsForUserId: userId });
    } catch (err: any) {
      set({ error: err.message });
    } finally {
      set({ isLoading: false });
    }
  },

  addToPlaylist: async (playlistId, song) => {
    try {
      await API.post(`/playlists/${playlistId}/add`, {
        music_id: song.id,
      });
      // Force: membership just changed on the server; a cached load would
      // leave the new song out of the playlist.
      await get().loadPlaylists(song.added_by, true);
    } catch (err: any) {
      set({ error: err.message });
    }
  },

  setSongDownloaded: (songId, downloaded = true) => {
    set((s) => ({
      music: s.music.map((m) =>
        m.id === songId ? { ...m, downloaded } : m
      ),
    }));
  },

  setSongsDownloaded: (ids) => {
    const idSet = new Set(ids);
    set((s) => ({
      music: s.music.map((m) =>
        idSet.has(m.id) ? { ...m, downloaded: true } : m
      ),
    }));
  },
}));
