import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { centralApi, getToken, setApiBase, setToken, type CentralMe } from "./api";

interface CentralAuthState {
  me: CentralMe | null;
  loading: boolean;
  login: (base: string, username: string, password: string) => Promise<void>;
  logout: () => Promise<void>;
  refresh: () => Promise<void>;
}

const CentralAuthContext = createContext<CentralAuthState | null>(null);

export function CentralAuthProvider({ children }: { children: ReactNode }) {
  const [me, setMe] = useState<CentralMe | null>(null);
  const [loading, setLoading] = useState(true);

  const refresh = useCallback(async () => {
    if (!getToken()) {
      setMe(null);
      setLoading(false);
      return;
    }
    try {
      setMe(await centralApi.get<CentralMe>("/auth/me"));
    } catch {
      setToken(null);
      setMe(null);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const login = useCallback(async (base: string, username: string, password: string) => {
    if (!setApiBase(base)) {
      throw new Error("Enter a valid Central address, for example http://127.0.0.1:9090");
    }
    const res = await centralApi.post<{ token: string }>("/auth/login", {
      username,
      password,
    });
    setToken(res.token);
    setMe(await centralApi.get<CentralMe>("/auth/me"));
  }, []);

  const logout = useCallback(async () => {
    try {
      await centralApi.post("/auth/logout");
    } catch {
      // A revoked or expired session still ends locally.
    }
    setToken(null);
    setMe(null);
  }, []);

  const value = useMemo(
    () => ({ me, loading, login, logout, refresh }),
    [me, loading, login, logout, refresh],
  );

  return (
    <CentralAuthContext.Provider value={value}>{children}</CentralAuthContext.Provider>
  );
}

export function useCentralAuth(): CentralAuthState {
  const ctx = useContext(CentralAuthContext);
  if (!ctx) throw new Error("useCentralAuth must be used inside CentralAuthProvider");
  return ctx;
}
