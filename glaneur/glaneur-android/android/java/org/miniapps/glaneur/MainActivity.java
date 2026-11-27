package org.miniapps.glaneur;

import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.Intent;
import android.media.MediaPlayer;
import android.media.MediaScannerConnection;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.Handler;
import android.provider.DocumentsContract;
import android.os.Looper;
import android.text.InputType;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.Toast;

import java.io.File;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Activité de Glaneur : la NativeActivity (l'interface est en Rust), plus
 * ce qui demande Java : boîtes de saisie de texte (clavier Android,
 * accents, dictée, coller), lecture du son pour choisir la coupe (avec les
 * fondus), ouverture des fichiers et des liens, liens partagés depuis
 * d'autres applis, écran maintenu allumé.
 *
 * Rust appelle les méthodes publiques depuis son fil ; les réponses des
 * boîtes de saisie sont déposées dans une file que Rust relève avec
 * takeResult(), sous la forme « étiquette \t ok|cancel \t texte ».
 */
public class MainActivity extends NativeActivity {
    private final ConcurrentLinkedQueue<String> results = new ConcurrentLinkedQueue<>();
    private final ConcurrentLinkedQueue<String> shared = new ConcurrentLinkedQueue<>();
    private final Handler handler = new Handler(Looper.getMainLooper());

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        takeShared(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        takeShared(intent);
    }

    private void takeShared(Intent intent) {
        if (intent == null || !Intent.ACTION_SEND.equals(intent.getAction())) return;
        String text = intent.getStringExtra(Intent.EXTRA_TEXT);
        if (text != null && !text.trim().isEmpty()) shared.add(text.trim());
    }

    /** Texte partagé depuis une autre appli (un lien YouTube…), ou null. */
    public String takeShared() {
        return shared.poll();
    }

    /** Prochaine réponse d'une boîte de saisie, ou null. */
    public String takeResult() {
        return results.poll();
    }

    /**
     * Dossiers : « bibliothèques natives \t fichiers \t cache \t Musique \t
     * Films ».
     */
    public String paths() {
        String music = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC).getAbsolutePath();
        String movies = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MOVIES).getAbsolutePath();
        return getApplicationInfo().nativeLibraryDir + "\t" + getFilesDir().getAbsolutePath() + "\t"
                + getCacheDir().getAbsolutePath() + "\t" + music + "\t" + movies;
    }

    /** Boîte de saisie d'une ligne de texte. */
    public void editText(final String tag, final String title, final String initial) {
        runOnUiThread(() -> {
            final EditText input = new EditText(this);
            input.setText(initial);
            input.setSelection(initial.length());
            input.setSingleLine(true);
            input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
            input.setImeOptions(EditorInfo.IME_ACTION_DONE);
            final AlertDialog dialog = new AlertDialog.Builder(this)
                    .setTitle(title)
                    .setView(input)
                    .setPositiveButton(android.R.string.ok,
                            (d, w) -> results.add(tag + "\tok\t" + input.getText().toString()))
                    .setNegativeButton(android.R.string.cancel, (d, w) -> results.add(tag + "\tcancel\t"))
                    .setOnCancelListener(d -> results.add(tag + "\tcancel\t"))
                    .create();
            // « OK » du clavier : comme le bouton.
            input.setOnEditorActionListener((v, action, event) -> {
                results.add(tag + "\tok\t" + input.getText().toString());
                dialog.dismiss();
                return true;
            });
            dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
            dialog.show();
            input.requestFocus();
        });
    }

    // --- Choix d'un dossier ------------------------------------------------

    private static final int REQ_FOLDER = 1;
    private final ConcurrentLinkedQueue<String> folders = new ConcurrentLinkedQueue<>();

    /**
     * Sélecteur de dossier d'Android. La réponse (takeFolder) est
     * « ok \t chemin » pour un dossier du stockage interne, traduit en
     * chemin (yt-dlp et ffmpeg écrivent dans des fichiers), « error \t
     * raison » sinon, « cancel \t ».
     */
    public void pickFolder() {
        runOnUiThread(() -> {
            try {
                startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), REQ_FOLDER);
            } catch (Exception e) {
                folders.add("error\t" + e);
            }
        });
    }

    /** Réponse du sélecteur de dossier, ou null. */
    public String takeFolder() {
        return folders.poll();
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != REQ_FOLDER) return;
        Uri uri = data != null ? data.getData() : null;
        if (result != RESULT_OK || uri == null) {
            folders.add("cancel\t");
            return;
        }
        // « primary:Music/Glaneur » : stockage interne, dossier Music/Glaneur.
        String id = DocumentsContract.getTreeDocumentId(uri);
        if (id != null && id.startsWith("primary:")) {
            String rel = id.substring("primary:".length());
            String root = Environment.getExternalStorageDirectory().getAbsolutePath();
            folders.add("ok\t" + (rel.isEmpty() ? root : root + "/" + rel));
        } else {
            folders.add("error\tnot-internal");
        }
    }

    private boolean askedNotifications;

    /**
     * Téléchargements en cours : `busy` > 0 lance (ou met à jour) le service
     * en arrière-plan et sa notification ; 0 l'arrête.
     */
    public void keepAlive(final int busy, final String text) {
        runOnUiThread(() -> {
            Intent service = new Intent(this, DownloadService.class);
            if (busy <= 0) {
                stopService(service);
                return;
            }
            // Android 13+ : la notification demande une permission.
            if (Build.VERSION.SDK_INT >= 33 && !askedNotifications
                    && checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                            != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                askedNotifications = true;
                requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 2);
            }
            service.putExtra(DownloadService.EXTRA_TEXT, text);
            try {
                if (Build.VERSION.SDK_INT >= 26) {
                    startForegroundService(service);
                } else {
                    startService(service);
                }
            } catch (Exception e) {
                android.util.Log.e("glaneur", "service : " + e);
            }
        });
    }

    // --- Lecture ------------------------------------------------------------

    private MediaPlayer player;
    private volatile boolean playing;
    private int generation;

    /** Lecture en cours ? */
    public boolean isPlaying() {
        return playing;
    }

    /**
     * Joue `path` de `fromMs` pendant `lengthMs`. Fondus (volume réglé au fil
     * de la lecture) : entrée de `fadeInMs` à partir de `keptStartMs`, sortie
     * de `fadeOutMs` finissant à `keptEndMs` (0 : aucun).
     */
    public void play(final String path, final int fromMs, final int lengthMs, final int keptStartMs,
            final int fadeInMs, final int keptEndMs, final int fadeOutMs) {
        playing = true;
        runOnUiThread(() -> {
            release();
            final int gen = ++generation;
            try {
                player = new MediaPlayer();
                player.setDataSource(path);
                player.prepare();
                if (Build.VERSION.SDK_INT >= 26) {
                    player.seekTo(fromMs, MediaPlayer.SEEK_CLOSEST);
                } else {
                    player.seekTo(fromMs);
                }
                player.setOnCompletionListener(mp -> stopPlayback());
                final float start = gain(fromMs, keptStartMs, fadeInMs, keptEndMs, fadeOutMs);
                player.setVolume(start, start);
                player.start();
                final long endAt = System.currentTimeMillis() + lengthMs;
                handler.post(new Runnable() {
                    @Override
                    public void run() {
                        if (gen != generation || player == null) return;
                        if (System.currentTimeMillis() >= endAt) {
                            stopPlayback();
                            return;
                        }
                        int pos = player.getCurrentPosition();
                        float g = gain(pos, keptStartMs, fadeInMs, keptEndMs, fadeOutMs);
                        player.setVolume(g, g);
                        handler.postDelayed(this, 30);
                    }
                });
            } catch (Exception e) {
                release();
                playing = false;
                Toast.makeText(this, e.toString(), Toast.LENGTH_LONG).show();
            }
        });
    }

    private static float gain(int pos, int start, int fadeIn, int end, int fadeOut) {
        if (pos < start || pos > end) return 1f;
        float g = 1f;
        if (fadeIn > 0) g = Math.min(g, (pos - start) / (float) fadeIn);
        if (fadeOut > 0) g = Math.min(g, (end - pos) / (float) fadeOut);
        return Math.max(0f, Math.min(1f, g));
    }

    private void release() {
        if (player != null) {
            try {
                player.stop();
            } catch (Exception ignored) {
            }
            player.release();
            player = null;
        }
    }

    /** Arrête la lecture. */
    public void stopPlayback() {
        playing = false;
        runOnUiThread(() -> {
            generation++;
            release();
        });
    }

    // --- Ouvrir -------------------------------------------------------------

    /**
     * Ouvre un lien (navigateur, appli YouTube) ou un fichier téléchargé
     * (lecteur de musique, de vidéo), retrouvé par le scanner de médias.
     */
    public void open(final String target) {
        runOnUiThread(() -> {
            try {
                if (target.startsWith("http://") || target.startsWith("https://")) {
                    startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(target)));
                    return;
                }
                File file = new File(target);
                if (file.isDirectory()) {
                    Toast.makeText(this, target, Toast.LENGTH_LONG).show();
                    return;
                }
                MediaScannerConnection.scanFile(this, new String[] {target}, null, (path, uri) -> {
                    if (uri == null) return;
                    Intent view = new Intent(Intent.ACTION_VIEW);
                    String name = path.toLowerCase();
                    view.setDataAndType(uri, name.endsWith(".mp3") ? "audio/mpeg" : "video/mp4");
                    view.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
                    try {
                        startActivity(view);
                    } catch (Exception e) {
                        runOnUiThread(() -> Toast.makeText(this, e.toString(), Toast.LENGTH_LONG).show());
                    }
                });
            } catch (Exception e) {
                Toast.makeText(this, e.toString(), Toast.LENGTH_LONG).show();
            }
        });
    }

    /** Signale un fichier nouveau ou modifié aux applis de musique. */
    public void scan(final String path) {
        MediaScannerConnection.scanFile(this, new String[] {path}, null, null);
    }
}
