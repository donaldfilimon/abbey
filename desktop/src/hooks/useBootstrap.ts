import { useCallback, useEffect, useRef, useState } from "react";
import {
  appBundleIdentity,
  appConnection,
  appStatus,
  appV3Grants,
  appV4AdminGrants,
  toIpcError,
} from "../ipc/client";
import type {
  BundleIdentity,
  ConnectionInfo,
  IpcError,
  RuntimeStatus,
  V3Capability,
  V4Capability,
} from "../ipc/generated";
export interface Bootstrap {
  status: RuntimeStatus;
  connection: ConnectionInfo;
  identity: BundleIdentity | null;
  v3Grants: V3Capability[];
  /** Separately negotiated v4 schema3 admin grants; empty until the daemon serves them. */
  v4AdminGrants: V4Capability[];
}
export function useBootstrap() {
  const [boot, setBoot] = useState<Bootstrap | null>(null);
  const [error, setError] = useState<IpcError | null>(null);
  const [loading, setLoading] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const generation = useRef(0);
  const retry = useCallback(() => {
    generation.current++;
    setBoot(null);
    setError(null);
    setLoading(true);
    setAttempt((n) => n + 1);
  }, []);
  useEffect(() => {
    const current = ++generation.current;
    // Start independent requests together; optional failures are nonfatal.
    const identity = appBundleIdentity().catch(() => null);
    const grants = appV3Grants().catch(() => ({
      capabilities: [] as V3Capability[],
    }));
    // Admin grants are optional until the Rust command exists / daemon serves
    // schema3 caps — missing command or empty set keeps admin surfaces withheld.
    const adminGrants = appV4AdminGrants().catch(() => ({
      capabilities: [] as V4Capability[],
    }));
    Promise.all([appStatus(), appConnection(), identity, grants, adminGrants])
      .then(([status, connection, identity, grants, admin]) => {
        if (generation.current === current) {
          setBoot({
            status,
            connection,
            identity,
            v3Grants: grants.capabilities,
            v4AdminGrants: admin.capabilities,
          });
          setLoading(false);
        }
      })
      .catch((cause: unknown) => {
        if (generation.current === current) {
          setError(toIpcError(cause));
          setLoading(false);
        }
      });
    return () => {
      generation.current++;
    };
  }, [attempt]);
  return { boot, error, loading, retry };
}
