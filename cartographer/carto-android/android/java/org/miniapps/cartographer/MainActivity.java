package org.miniapps.cartographer;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.ContentValues;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.ImageDecoder;
import android.net.Uri;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.provider.MediaStore;
import android.text.InputType;
import android.view.WindowManager;
import android.widget.EditText;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Activité de Cartographer : la NativeActivity (l'interface est en Rust),
 * plus ce qui demande Java : boîtes de saisie de texte (clavier Android,
 * accents, dictée), photos (appareil photo, galerie), choix d'une image de
 * carte, écran maintenu allumé.
 *
 * Rust appelle les méthodes publiques depuis son fil ; les résultats sont
 * déposés dans une file que Rust relève avec takeResult(), sous la forme
 * « étiquette \t ok|cancel|error \t valeur ».
 */
public class MainActivity extends NativeActivity {
    private static final int REQ_PICK = 1;
    private static final int REQ_CAMERA = 2;
    private static final int REQ_MAP = 3;
    /** Côté le plus long des photos enregistrées, en pixels. */
    private static final int MAX_PHOTO_SIDE = 3000;

    private final ConcurrentLinkedQueue<String> results = new ConcurrentLinkedQueue<>();
    private String pendingTag;
    private File photoDir;
    private Uri cameraUri;

    private void post(String tag, String status, String value) {
        results.add(tag + "\t" + status + "\t" + (value == null ? "" : value));
    }

    /** Prochain résultat, ou null. */
    public String takeResult() {
        return results.poll();
    }

    /** Boîte de saisie de texte (ou de nombre). */
    public void editText(final String tag, final String title, final String initial, final boolean numeric,
            final boolean multiline) {
        runOnUiThread(() -> {
            final EditText input = new EditText(this);
            input.setText(initial);
            input.setSelection(initial.length());
            if (numeric) {
                input.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
            } else {
                int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES;
                if (multiline) type |= InputType.TYPE_TEXT_FLAG_MULTI_LINE;
                input.setInputType(type);
            }
            AlertDialog dialog = new AlertDialog.Builder(this)
                    .setTitle(title)
                    .setView(input)
                    .setPositiveButton(android.R.string.ok, (d, w) -> post(tag, "ok", input.getText().toString()))
                    .setNegativeButton(android.R.string.cancel, (d, w) -> post(tag, "cancel", null))
                    .setOnCancelListener(d -> post(tag, "cancel", null))
                    .create();
            dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
            dialog.show();
            input.requestFocus();
        });
    }

    /** Choisir une photo dans la galerie ; elle est copiée dans `dir`. */
    public void pickPhoto(final String tag, final String dir) {
        pendingTag = tag;
        photoDir = new File(dir);
        runOnUiThread(() -> {
            Intent intent;
            if (Build.VERSION.SDK_INT >= 33) {
                intent = new Intent(MediaStore.ACTION_PICK_IMAGES);
            } else {
                intent = new Intent(Intent.ACTION_GET_CONTENT);
                intent.setType("image/*");
            }
            try {
                startActivityForResult(intent, REQ_PICK);
            } catch (Exception e) {
                post(tag, "error", e.toString());
            }
        });
    }

    /**
     * Prendre une photo avec l'appareil photo ; elle est copiée dans `dir`
     * (et reste aussi dans la galerie, dossier Pictures/Cartographer).
     */
    public void takePhoto(final String tag, final String dir) {
        pendingTag = tag;
        photoDir = new File(dir);
        runOnUiThread(() -> {
            try {
                ContentValues values = new ContentValues();
                values.put(MediaStore.Images.Media.DISPLAY_NAME, "cartographer_" + System.currentTimeMillis() + ".jpg");
                values.put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg");
                values.put(MediaStore.Images.Media.RELATIVE_PATH, "Pictures/Cartographer");
                cameraUri = getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
                Intent intent = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
                intent.putExtra(MediaStore.EXTRA_OUTPUT, cameraUri);
                intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                startActivityForResult(intent, REQ_CAMERA);
            } catch (Exception e) {
                post(tag, "error", e.toString());
            }
        });
    }

    /**
     * Choisir une image de carte (n'importe où : stockage, carte SD, clé
     * USB...). Elle n'est pas copiée : la réponse est « descripteur \t taille
     * \t nom », Rust lit le fichier par son descripteur et le ferme.
     */
    public void openMap(final String tag) {
        pendingTag = tag;
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("image/*");
            try {
                startActivityForResult(intent, REQ_MAP);
            } catch (Exception e) {
                post(tag, "error", e.toString());
            }
        });
    }

    /**
     * Nom de l'appareil : celui choisi dans les paramètres d'Android
     * (« À propos du téléphone »), sinon le modèle.
     */
    public String deviceName() {
        String name = null;
        try {
            name = android.provider.Settings.Global.getString(getContentResolver(), "device_name");
        } catch (Exception ignored) {
        }
        if (name == null || name.trim().isEmpty()) {
            try {
                name = android.provider.Settings.Secure.getString(getContentResolver(), "bluetooth_name");
            } catch (Exception ignored) {
            }
        }
        if (name == null || name.trim().isEmpty()) name = Build.MODEL;
        return name;
    }

    /** Garder l'écran allumé (long travail en cours) ou non. */
    public void keepScreenOn(final boolean on) {
        runOnUiThread(() -> {
            if (on) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
    }

    private void mapChosen(String tag, Intent data) {
        Uri uri = data != null ? data.getData() : null;
        if (uri == null) {
            post(tag, "cancel", null);
            return;
        }
        try {
            String name = "";
            long size = 0;
            String[] columns = {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
            try (Cursor c = getContentResolver().query(uri, columns, null, null, null)) {
                if (c != null && c.moveToFirst()) {
                    if (!c.isNull(0)) name = c.getString(0);
                    if (!c.isNull(1)) size = c.getLong(1);
                }
            }
            ParcelFileDescriptor pfd = getContentResolver().openFileDescriptor(uri, "r");
            if (pfd == null) throw new Exception("no file");
            int fd = pfd.detachFd();
            post(tag, "ok", fd + "\t" + size + "\t" + name.replace('\t', ' '));
        } catch (Exception e) {
            post(tag, "error", e.toString());
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        final String tag = pendingTag;
        if (request == REQ_MAP) {
            if (result == Activity.RESULT_OK) {
                mapChosen(tag, data);
            } else {
                post(tag, "cancel", null);
            }
            return;
        }
        if (request != REQ_PICK && request != REQ_CAMERA) return;
        if (result != Activity.RESULT_OK) {
            if (request == REQ_CAMERA && cameraUri != null) {
                try {
                    getContentResolver().delete(cameraUri, null, null);
                } catch (Exception ignored) {
                }
            }
            post(tag, "cancel", null);
            return;
        }
        final Uri source = request == REQ_CAMERA ? cameraUri : (data != null ? data.getData() : null);
        if (source == null) {
            post(tag, "error", "no image");
            return;
        }
        final File dir = photoDir;
        new Thread(() -> {
            try {
                dir.mkdirs();
                File out = new File(dir, "photo_" + System.currentTimeMillis() + ".jpg");
                saveAsJpeg(source, out);
                post(tag, "ok", out.getName());
            } catch (Exception e) {
                post(tag, "error", e.toString());
            }
        }).start();
    }

    /**
     * Ré-encode l'image en JPEG (au plus MAX_PHOTO_SIDE px, orientation
     * appliquée) : lisible côté Rust quel que soit le format d'origine (HEIC...).
     */
    private void saveAsJpeg(Uri source, File out) throws Exception {
        if (Build.VERSION.SDK_INT >= 28) {
            ImageDecoder.Source src = ImageDecoder.createSource(getContentResolver(), source);
            Bitmap bitmap = ImageDecoder.decodeBitmap(src, (decoder, info, s) -> {
                int w = info.getSize().getWidth();
                int h = info.getSize().getHeight();
                int longest = Math.max(w, h);
                if (longest > MAX_PHOTO_SIDE) {
                    float f = (float) MAX_PHOTO_SIDE / longest;
                    decoder.setTargetSize(Math.round(w * f), Math.round(h * f));
                }
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
            });
            try (OutputStream os = new FileOutputStream(out)) {
                bitmap.compress(Bitmap.CompressFormat.JPEG, 88, os);
            }
            bitmap.recycle();
        } else {
            try (InputStream in = getContentResolver().openInputStream(source);
                    OutputStream os = new FileOutputStream(out)) {
                byte[] buf = new byte[1 << 16];
                int n;
                while ((n = in.read(buf)) > 0) os.write(buf, 0, n);
            }
        }
    }
}
