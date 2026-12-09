// ============================================================
// UserManagement.jsx — CRUD user & role (PageKit).
//
// Commands: list_users, create_user, update_user, deactivate_user,
//           set_security_questions, get_security_questions_admin
//
// NOTE — Tauri 2 IPC arg naming:
//   Rust snake_case params (e.g. user_id) are deserialized from
//   camelCase JSON keys (e.g. userId) by the #[tauri::command] macro.
//   Always send camelCase from JS to Tauri 2 commands.
// ============================================================
import { useEffect, useState, useCallback } from "react";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import SearchSelect from "../components/SearchSelect";
import {
  PageShell, DataPanel, DataTable, FormModal, InfoNote, StatusBadge, useSearchFilter,
} from "../components/PageKit";
import { ServerManagedBanner } from "../components/setup/SetupChecklistCard";

/**
 * Filters and normalizes security question entries from form state
 * into the shape expected by Tauri commands (set_security_questions, create_user).
 *
 * Applies DRY principle — this exact filter+map pattern repeated in 2 places:
 * 1. save() edit-mode branch (set_security_questions)
 * 2. save() create-mode branch (create_user req.questions)
 *
 * @param {Array<{pertanyaan: string, jawaban: string}>} questions - Raw form state rows
 * @returns {Array<{pertanyaan: string, jawaban: string}>} Only filled rows, both fields trimmed
 */
function buildFilledQuestions(questions) {
  // Keep only rows where both pertanyaan and jawaban are non-empty after trim
  return questions
    .filter((q) => q.pertanyaan.trim() && q.jawaban.trim())
    .map((q) => ({
      pertanyaan: q.pertanyaan.trim(),
      jawaban: q.jawaban.trim(),
    }));
}

/**
 * Maps role string to StatusBadge tone variant.
 * admin/inventori → primary, supervisor → warning, kasir → success.
 *
 * @param {string} role - Role string from user record
 * @returns {string} Tone name for StatusBadge component
 */
function roleTone(role) {
  if (role === "admin") return "primary";
  if (role === "supervisor") return "warning";
  if (role === "kasir") return "success";
  if (role === "inventori") return "primary";
  return "neutral";
}

/**
 * Halaman manajemen user: list, tambah, nonaktifkan.
 */
export default function UserManagement() {
  const { addToast } = useToast();
  const [users, setUsers] = useState([]);
  const [currentUser, setCurrentUser] = useState(null);
  const [loading, setLoading] = useState(true);
  const [showModal, setShowModal] = useState(false);
  const [saving, setSaving] = useState(false);
  const [form, setForm] = useState({ username: "", password: "", namaLengkap: "", role: "kasir" });
  const [errors, setErrors] = useState({});
  const [deactivatingId, setDeactivatingId] = useState(null);
  const [editMode, setEditMode] = useState(false);
  const [editUserId, setEditUserId] = useState(null);
  const [securityQuestions, setSecurityQuestions] = useState([]);
  // True bila perangkat ini Client PC — akun pengguna dikelola Server.
  const [isClientPc, setIsClientPc] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const data = await invoke("list_users");
      setUsers(Array.isArray(data) ? data : []);
    } catch (err) {
      addToast(String(err), "error");
    } finally {
      setLoading(false);
    }
  }, [addToast]);

  useEffect(() => {
    load();
    invoke("get_current_user").then(setCurrentUser).catch(() => {});
  }, [load]);

  /**
   * Deteksi mode Client PC sekali saat halaman dibuka.
   *
   * Side effects:
   * - Hanya state lokal `isClientPc`; tidak menulis database.
   * - Gagal membaca config dianggap bukan Client PC (perilaku lama aman).
   */
  useEffect(() => {
    let cancelled = false;
    invoke("get_runtime_config")
      .then((config) => {
        if (!cancelled) setIsClientPc(config?.mode === "client_pc");
      })
      .catch(() => {});
    return () => { cancelled = true; };
  }, []);

  const { query, setQuery, filtered } = useSearchFilter(
    users,
    (u) => `${u.username || ""} ${u.nama_lengkap || ""} ${u.role || ""}`
  );

  const aktif = users.filter((u) => u.is_active).length;
  const nonaktif = users.length - aktif;

  /**
   * Buka modal tambah user baru.
   *
   * Side effects:
   * - State modal/form lokal. Tidak melakukan apa pun pada Client PC.
   */
  const openNew = () => {
    if (isClientPc) return;
    setForm({ username: "", password: "", namaLengkap: "", role: "kasir" });
    setErrors({});
    setEditMode(false);
    setSecurityQuestions([]);
    setShowModal(true);
  };

  /**
   * Buka modal edit user dan muat pertanyaan keamanannya.
   *
   * Parameters:
   * - `user`: baris user yang akan diubah.
   *
   * Side effects:
   * - `get_security_questions_admin` (baca saja) + state modal lokal.
   * - Tidak melakukan apa pun pada Client PC.
   */
  const openEdit = (user) => {
    if (isClientPc) return;
    setForm({
      username: user.username,
      password: "",
      namaLengkap: user.nama_lengkap || "",
      role: user.role,
    });
    setErrors({});
    setEditMode(true);
    setEditUserId(user.id);
    // Load security questions for this user.
    // Tauri 2 deserializes Rust snake_case params (user_id) from camelCase (userId).
    invoke("get_security_questions_admin", { userId: user.id })
      .then((qs) => {
        setSecurityQuestions((qs || []).map((q) => ({
          pertanyaan: q.pertanyaan,
          jawaban: q.jawaban,
        })));
      })
      .catch(() => setSecurityQuestions([]));
    setShowModal(true);
  };

  const validate = () => {
    const e = {};
    if (!editMode && form.username.trim().length < 3) e.username = "Username min 3 karakter";
    if (!editMode && form.password.length < 6) e.password = "Password min 6 karakter";
    if (editMode && form.password.length > 0 && form.password.length < 6) e.password = "Password min 6 karakter";
    if (!form.role) e.role = "Role wajib dipilih";
    // Admin users must have at least 1 security question
    if (form.role === "admin") {
      const filled = securityQuestions.filter((q) => q.pertanyaan.trim() && q.jawaban.trim());
      if (filled.length === 0) {
        e.questions = "Admin wajib memiliki minimal 1 pertanyaan keamanan";
      }
    }
    return e;
  };

  /**
   * Buat user baru atau update user via create_user/update_user.
   *
   * Parameters:
   * - `evt`: submit event dari FormModal.
   *
   * Returns:
   * - `Promise<void>`
   *
   * Side effects:
   * - `update_user`/`create_user` + `set_security_questions` menulis `users`.
   * - Dibatalkan lebih awal pada Client PC: tidak ada IPC tulis.
   */
  const save = async (evt) => {
    evt.preventDefault();
    if (isClientPc) {
      addToast("Akun pengguna dikelola oleh Server Kasir", "error");
      return;
    }
    const e = validate();
    if (Object.keys(e).length) {
      setErrors(e);
      return;
    }
    setSaving(true);
    try {
      if (editMode) {
        await invoke("update_user", {
          req: {
            id: editUserId,
            nama_lengkap: form.namaLengkap.trim() || null,
            role: form.role,
            password: form.password || null,
          },
        });
        // Build normalized question list and save via Tauri command.
        // userId (camelCase) required — Tauri 2 maps Rust snake_case params to camelCase.
        const filledQuestions = buildFilledQuestions(securityQuestions);
        await invoke("set_security_questions", {
          userId: editUserId,
          questions: filledQuestions,
        });
        addToast("User berhasil diperbarui", "success");
        // Notify App.jsx to refresh currentUser (clears must_change_password banner)
        window.dispatchEvent(new CustomEvent("user-updated"));
      } else {
        // Use shared helper to normalize questions — DRY, same logic as edit-mode path
        const questions = buildFilledQuestions(securityQuestions);
        await invoke("create_user", {
          req: {
            username: form.username.trim(),
            password: form.password,
            nama_lengkap: form.namaLengkap.trim() || null,
            role: form.role,
            questions: questions.length > 0 ? questions : undefined,
          },
        });
        addToast("User berhasil ditambahkan", "success");
      }
      setShowModal(false);
      load();
    } catch (err) {
      addToast(String(err), "error");
    } finally {
      setSaving(false);
    }
  };

  /**
   * Nonaktifkan user via deactivate_user.
   *
   * Parameters:
   * - `user`: baris user yang dinonaktifkan.
   *
   * Returns:
   * - `Promise<void>`
   *
   * Side effects:
   * - `deactivate_user` menulis `users.is_active = 0`.
   * - Dibatalkan lebih awal pada Client PC: tidak ada IPC tulis.
   */
  const deactivate = async (user) => {
    if (isClientPc) return;
    if (!confirm(`Nonaktifkan user "${user.username}"? User tidak bisa login setelah ini.`)) return;
    setDeactivatingId(user.id);
    try {
      await invoke("deactivate_user", { id: Number(user.id) });
      addToast(`User ${user.username} dinonaktifkan`, "success");
      load();
    } catch (err) {
      addToast(String(err), "error");
    } finally {
      setDeactivatingId(null);
    }
  };

  const setField = (name, value) => {
    setForm((p) => ({ ...p, [name]: value }));
    setErrors((p) => ({ ...p, [name]: null }));
    // Auto add first security question row when switching role to admin
    if (name === "role" && value === "admin") {
      setSecurityQuestions((prev) => prev.length === 0 ? [{ pertanyaan: "", jawaban: "" }] : prev);
    }
  };

  const addQuestion = () => {
    if (securityQuestions.length >= 3) return;
    setSecurityQuestions((prev) => [...prev, { pertanyaan: "", jawaban: "" }]);
  };

  const removeQuestion = (idx) => {
    setSecurityQuestions((prev) => prev.filter((_, i) => i !== idx));
  };

  const setQuestion = (idx, field, value) => {
    setSecurityQuestions((prev) =>
      prev.map((q, i) => (i === idx ? { ...q, [field]: value } : q))
    );
  };

  const columns = [
    {
      key: "user",
      label: "User",
      render: (u) => (
        <div style={{ display: "flex", alignItems: "center", gap: 10, opacity: u.is_active ? 1 : 0.55 }}>
          <span
            className="material-symbols-outlined"
            style={{ color: u.is_active ? "var(--color-primary)" : "var(--color-text-secondary)" }}
          >
            person
          </span>
          <div>
            <b>{u.username}</b>
            {u.nama_lengkap && (
              <div className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                {u.nama_lengkap}
              </div>
            )}
          </div>
        </div>
      ),
    },
    {
      key: "role",
      label: "Role",
      render: (u) => <StatusBadge label={u.role} tone={roleTone(u.role)} />,
    },
    {
      key: "status",
      label: "Status",
      render: (u) => (
        u.is_active
          ? <StatusBadge label="Aktif" tone="success" />
          : <StatusBadge label="Nonaktif" tone="danger" />
      ),
    },
    {
      key: "aksi",
      label: "",
      align: "right",
      render: (u) => (
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          {currentUser?.role === "admin" && (
            <button
              type="button"
              className="btn-icon"
              onClick={() => openEdit(u)}
              disabled={isClientPc}
              title={isClientPc ? "Dikelola oleh Server (hanya baca)" : "Edit user"}
              aria-label={`Edit ${u.username}`}
              style={isClientPc ? { opacity: 0.45, cursor: "not-allowed" } : undefined}
            >
              <span className="material-symbols-outlined" style={{ color: "#2563EB" }}>edit</span>
            </button>
          )}
          {currentUser?.role === "admin" && u.is_active && (
            <button
              type="button"
              className="btn-icon"
              onClick={() => deactivate(u)}
              disabled={deactivatingId === u.id || isClientPc}
              title={isClientPc ? "Dikelola oleh Server (hanya baca)" : "Nonaktifkan user"}
              aria-label={`Nonaktifkan ${u.username}`}
              style={isClientPc ? { opacity: 0.45, cursor: "not-allowed" } : undefined}
            >
              {deactivatingId === u.id
                ? <span className="spinner" style={{ width: 16, height: 16 }} />
                : <span className="material-symbols-outlined" style={{ color: "#B91C1C" }}>person_off</span>}
            </button>
          )}
        </div>
      ),
    },
  ];

  return (
    <PageShell
      eyebrow="SISTEM"
      title="User Management"
      description="Kelola pengguna dan hak akses. Kasir = POS saja; Supervisor = semua kecuali user; Admin = penuh."
      actions={
        currentUser?.role === "admin" && (
          <button
            type="button"
            className="btn-primary"
            onClick={openNew}
            disabled={isClientPc}
            title={isClientPc ? "Dikelola oleh Server (hanya baca)" : undefined}
            style={{ minHeight: 44 }}
          >
            <span className="material-symbols-outlined">person_add</span> Tambah User
          </button>
        )
      }
      stats={[
        { label: "Total", value: users.length, icon: "group" },
        { label: "Aktif", value: aktif, icon: "check_circle", tone: "#047857" },
        { label: "Nonaktif", value: nonaktif, icon: "person_off", tone: "#B91C1C" },
      ]}
    >
      <InfoNote>
        Username min 3 karakter, password min 6. User nonaktif tidak bisa login. Hanya admin yang mengelola user.
      </InfoNote>

      {isClientPc && (
        <ServerManagedBanner
          icon="manage_accounts"
          description="Akun pengguna dan hak akses dikelola di Server Kasir agar satu login berlaku untuk semua perangkat. Daftar di bawah hanya untuk dilihat."
        />
      )}

      <DataPanel
        searchValue={query}
        onSearch={setQuery}
        searchPlaceholder="Cari username / nama / role..."
        onRefresh={load}
        loading={loading}
        isEmpty={!loading && filtered.length === 0}
        emptyIcon="group"
        emptyTitle="Belum ada user"
        emptyHint="Klik Tambah User untuk membuat akun pertama."
      >
        <DataTable columns={columns} rows={filtered} rowKey={(u) => u.id} />
      </DataPanel>

      {showModal && (
        <FormModal
          title={editMode ? "Edit User" : "Tambah User Baru"}
          description={editMode ? "Ubah nama lengkap, role, atau ganti password." : "Isi username, password, dan role. Username tidak bisa diubah setelah dibuat."}
          onClose={() => setShowModal(false)}
          onSubmit={save}
          submitLabel={editMode ? "Simpan Perubahan" : "Tambah User"}
          submitting={saving}
        >
          <label className="input-label">Username *</label>
          <input
            className="input-field"
            value={form.username}
            onChange={(e) => setField("username", e.target.value)}
            placeholder="min. 3 karakter"
            disabled={editMode}
            autoFocus={!editMode}
          />
          {errors.username && (
            <p style={{ fontSize: 11, color: "var(--color-error)", marginBottom: 8 }}>{errors.username}</p>
          )}

          <label className="input-label">{editMode ? "Password Baru" : "Password *"}</label>
          <input
            className="input-field"
            type="password"
            value={form.password}
            onChange={(e) => setField("password", e.target.value)}
            placeholder={editMode ? "Kosongkan jika tidak ingin diubah" : "min. 6 karakter"}
            autoFocus={editMode}
          />
          {errors.password && (
            <p style={{ fontSize: 11, color: "var(--color-error)", marginBottom: 8 }}>{errors.password}</p>
          )}

          <label className="input-label">Nama Lengkap</label>
          <input
            className="input-field"
            value={form.namaLengkap}
            onChange={(e) => setField("namaLengkap", e.target.value)}
            placeholder="Opsional"
          />

          <label className="input-label">Role *</label>
          <SearchSelect
            value={form.role}
            onChange={(value) => setField("role", value)}
            options={[{ value: "kasir", label: "Kasir — akses POS, shift, dan laporan" }, { value: "inventori", label: "Inventori — produk, gudang, pembelian, dan stok" }, { value: "supervisor", label: "Supervisor — semua kecuali manajemen user" }, { value: "admin", label: "Admin — akses penuh" }]}
            placeholder="Pilih role"
          />
          {errors.role && (
            <p style={{ fontSize: 11, color: "var(--color-error)", marginBottom: 8 }}>{errors.role}</p>
          )}

          {errors.questions && (
            <p style={{ fontSize: 11, color: "var(--color-error)", marginBottom: 8 }}>{errors.questions}</p>
          )}

          {(editMode || form.role === "admin") && (
            <>
              <hr style={{ margin: "16px 0", border: "none", borderTop: "1px solid var(--color-outline-variant, #ddd)" }} />
              <p className="input-label" style={{ marginBottom: 8, fontWeight: 600 }}>
                Pertanyaan Keamanan{" "}
                <span style={{ fontWeight: 400, color: "var(--color-text-secondary)" }}>
                  ({form.role === "admin" ? "wajib" : "opsional"}, maks. 3)
                </span>
              </p>
              {securityQuestions.map((q, idx) => (
                <div key={idx} style={{ marginBottom: 12, padding: 12, border: "1px solid var(--color-outline-variant, #ddd)", borderRadius: 8, position: "relative" }}>
                  <button
                    type="button"
                    className="btn-icon"
                    onClick={() => removeQuestion(idx)}
                    style={{ position: "absolute", top: 4, right: 4 }}
                    title="Hapus pertanyaan"
                  >
                    <span className="material-symbols-outlined" style={{ fontSize: 16, color: "#B91C1C" }}>close</span>
                  </button>
                  <label className="input-label">Pertanyaan {idx + 1}</label>
                  <input
                    className="input-field"
                    value={q.pertanyaan}
                    onChange={(e) => setQuestion(idx, "pertanyaan", e.target.value)}
                    placeholder="Contoh: Siapa nama hewan peliharaan pertama Anda?"
                  />
                  <label className="input-label">Jawaban</label>
                  <input
                    className="input-field"
                    value={q.jawaban}
                    onChange={(e) => setQuestion(idx, "jawaban", e.target.value)}
                    placeholder="Jawaban (tidak case-sensitive)"
                  />
                </div>
              ))}
              {securityQuestions.length < 3 && (
                <button type="button" className="btn-secondary" onClick={addQuestion} style={{ width: "100%" }}>
                  + Tambah Pertanyaan
                </button>
              )}
            </>
          )}
        </FormModal>
      )}
    </PageShell>
  );
}
