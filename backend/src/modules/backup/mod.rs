//! Backup & disaster-recovery status registry (phase 9,
//! issue #13, FR-BACKUP-01/02): the in-app record of backup
//! runs and restore drills plus the computed RPO/RTO/
//! retention status. This module never runs `pg_dump`,
//! encrypts, uploads or restores anything — the external
//! backup job (owner infrastructure, not decided yet) or an
//! operator records evidence here, and the status endpoint
//! judges that evidence. Backup metadata covers the whole
//! database, so every handler passes
//! `rbac::require_platform_permission`: platform operations
//! only, no tenant role reads it.
pub mod handler;
