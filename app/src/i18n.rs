//! Interface texts and the active language.

use std::sync::atomic::{AtomicU8, Ordering};

use thunderdb_core::{Lang, Text};

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    let code = match lang {
        Lang::Es => 0,
        Lang::Ca => 1,
        Lang::En => 2,
    };
    LANG.store(code, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Ca,
        2 => Lang::En,
        _ => Lang::Es,
    }
}

/// Text in the active language.
pub fn tr(text: Text) -> &'static str {
    text.get(lang())
}

/// Number with a thousands separator (dot; comma in English).
pub fn number(value: usize) -> String {
    let separator = if lang() == Lang::En { ',' } else { '.' };
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

/// Decimals with a comma, except in English: `decimal(format!("{x:.2}"))`.
pub fn decimal(text: String) -> String {
    if lang() == Lang::En {
        text
    } else {
        text.replace('.', ",")
    }
}

/// Quantity with its name: `1 key`, `2,000 keys`.
pub fn count(value: usize, one: Text, many: Text) -> String {
    format!(
        "{} {}",
        number(value),
        tr(if value == 1 { one } else { many })
    )
}

macro_rules! texts {
    ($($(#[$attr:meta])* $name:ident = $es:literal, $ca:literal, $en:literal;)*) => {
        $($(#[$attr])* pub const $name: Text = Text::new($es, $ca, $en);)*
    };
}

texts! {
    ADD = "Añadir", "Afegeix", "Add";
    ADD_FAVORITE = "Añadir a favoritas", "Afegeix a preferides", "Add to favorites";
    ADD_ITEM = "Añadir un elemento", "Afegeix un element", "Add an item";
    CLEAR_SELECTION = "Quitar la selección", "Treu la selecció", "Clear selection";
    CONNECTION_ONE = "conexión", "connexió", "connection";
    CONNECTION_MANY = "conexiones", "connexions", "connections";
    DELETE_PROFILES = "¿Borrar estas conexiones?", "Vols esborrar aquestes connexions?", "Delete these connections?";
    DELETE_PROFILES_BODY = "Se borran también sus contraseñas guardadas y su historial. No se puede deshacer.", "També s'esborren les contrasenyes desades i l'historial. No es pot desfer.", "Their saved passwords and history are deleted too. This cannot be undone.";
    FOLDER = "Carpeta", "Carpeta", "Folder";
    FOLDERS = "Carpetas", "Carpetes", "Folders";
    DROP_NO_FOLDER = "Suelta aquí para sacarla de la carpeta", "Deixa-la anar aquí per treure-la de la carpeta", "Drop here to take it out of its folder";
    MOVE_DOWN = "Bajar", "Baixa", "Move down";
    MOVE_UP = "Subir", "Puja", "Move up";
    OUT_OF_FOLDER = "Sacar de la carpeta", "Treu de la carpeta", "Take out of the folder";
    FOLDER_RENAME = "Cambiar el nombre de la carpeta…", "Canvia el nom de la carpeta…", "Rename folder…";
    FOLD_ALL = "Plegar todas las carpetas", "Plega totes les carpetes", "Collapse all folders";
    HELP = "Ayuda", "Ajuda", "Help";
    HELP_INTRO = "Qué hace cada parte de la aplicación. Pulsa un tema para abrirlo.", "Què fa cada part de l'aplicació. Prem un tema per obrir-lo.", "What each part of the application does. Click a topic to open it.";
    HELP_SEARCH = "Buscar en la ayuda", "Cerca a l'ajuda", "Search the help";
    MOVE_TO_FOLDER = "Mover a carpeta…", "Mou a una carpeta…", "Move to folder…";
    NEW_FOLDER = "Nueva carpeta", "Carpeta nova", "New folder";
    OPEN_ALL = "Abrir todas", "Obre-les totes", "Open all";
    SEARCH_CONNECTIONS = "Buscar conexión", "Cerca una connexió", "Search connections";
    SELECT = "Seleccionar", "Selecciona", "Select";
    SELECTED_ONE = "seleccionada", "seleccionada", "selected";
    SELECTED_MANY = "seleccionadas", "seleccionades", "selected";
    SHORTCUT_PICK = "Seleccionar varias conexiones de la lista (también con su casilla)", "Selecciona diverses connexions de la llista (també amb la seva casella)", "Select several connections of the list (also with their box)";
    SHORTCUT_PICK_ALL = "Seleccionar todas, con el ratón sobre la lista", "Selecciona-les totes, amb el ratolí sobre la llista", "Select them all, with the mouse over the list";
    SHORTCUT_PICK_DELETE = "Borrar las seleccionadas, con el ratón sobre la lista", "Esborra les seleccionades, amb el ratolí sobre la llista", "Delete the selected ones, with the mouse over the list";
    UNFOLD_ALL = "Desplegar todas las carpetas", "Desplega totes les carpetes", "Expand all folders";
    ADVANCED = "Avanzado", "Avançat", "Advanced";
    ALL_CONNECTIONS = "Todas", "Totes", "All";
    ANOTHER_FIELD = "Otro campo", "Un altre camp", "Another field";
    APPEARANCE = "Aspecto", "Aspecte", "Appearance";
    AT_THE_END = "Al final", "Al final", "At the end";
    AT_THE_START = "Al principio", "Al principi", "At the start";
    BAD_JSON = "El texto no es JSON válido", "El text no és JSON vàlid", "The text is not valid JSON";
    BLOCKED = "en espera", "en espera", "waiting";
    CANCEL = "Cancelar", "Cancel·la", "Cancel";
    CANNOT_EDIT = "Solo se puede editar texto de hasta", "Només es pot editar text de fins a", "Editing is limited to text up to";
    CANNOT_UNDO = "No se puede deshacer.", "No es pot desfer.", "This cannot be undone.";
    CHANGE_EXPIRY = "Cambiar la caducidad", "Canvia la caducitat", "Change expiry";
    CHANNEL = "Canal", "Canal", "Channel";
    CHANNEL_HELP = "Con * o ? se escuchan todos los canales que encajen con el patrón.", "Amb * o ? s'escolten tots els canals que encaixin amb el patró.", "With * or ? you listen to every channel matching the pattern.";
    CHANNEL_OR_PATTERN = "Canal o patrón: avisos:*", "Canal o patró: avisos:*", "Channel or pattern: alerts:*";
    CLEAR = "Limpiar", "Neteja", "Clear";
    CLIENTS = "Clientes", "Clients", "Clients";
    CLOSE = "Cerrar", "Tanca", "Close";
    SHORTCUTS = "Atajos de teclado", "Dreceres de teclat", "Keyboard shortcuts";
    SHORTCUT_RUN = "Ejecutar la sentencia, la consulta o el comando", "Executa la sentència, la consulta o l'ordre", "Run the statement, the query or the command";
    SHORTCUT_RUN_ALL = "Ejecutar todo el script (PostgreSQL)", "Executa tot l'script (PostgreSQL)", "Run the whole script (PostgreSQL)";
    SHORTCUT_SUGGEST = "Sugerencias de autocompletado", "Suggeriments d'autocompletat", "Autocomplete suggestions";
    SHORTCUT_EXPLAIN = "Plan de ejecución con EXPLAIN (PostgreSQL)", "Pla d'execució amb EXPLAIN (PostgreSQL)", "Execution plan with EXPLAIN (PostgreSQL)";
    SHORTCUT_FORMAT = "Dar formato al SQL", "Dona format a l'SQL", "Format the SQL";
    SHORTCUT_SAVE_VALUE = "Guardar el valor que se edita (Redis)", "Desa el valor que s'edita (Redis)", "Save the value being edited (Redis)";
    SHORTCUT_ENTER = "Guardar o aceptar el formulario abierto", "Desa o accepta el formulari obert", "Save or accept the open form";
    SHORTCUT_ESCAPE = "Cerrar el formulario o los ajustes", "Tanca el formulari o la configuració", "Close the form or the settings";
    SHORTCUT_TABS = "Pestaña siguiente o anterior", "Pestanya següent o anterior", "Next or previous tab";
    SHORTCUT_CLOSE_TAB = "Cerrar la pestaña", "Tanca la pestanya", "Close the tab";
    SHORTCUT_SETTINGS = "Ajustes", "Configuració", "Settings";
    SHORTCUT_HELP = "Esta lista", "Aquesta llista", "This list";
    SHORTCUT_PERF = "Medidor de rendimiento", "Mesurador de rendiment", "Performance meter";
    CLOSE_ANYWAY = "Cerrar igualmente", "Tanca igualment", "Close anyway";
    COMPACT_JSON = "Compactar", "Compacta", "Compact";
    CONNECTING = "Conectando…", "Connectant…", "Connecting…";
    CONNECTIONS = "Conexiones", "Connexions", "Connections";
    CONNECTION_TYPE = "¿Qué tipo de conexión?", "Quin tipus de connexió?", "What kind of connection?";
    CONSOLE = "Consola", "Consola", "Console";
    CONTINUE = "Continuar", "Continua", "Continue";
    COPY = "Copiar", "Copia", "Copy";
    COPY_LINE = "Copiar la línea", "Copia la línia", "Copy line";
    COPY_SELECTION = "Copiar lo seleccionado", "Copia la selecció", "Copy selection";
    DRAG_TO_SELECT = "Arrastra para seleccionar texto; Ctrl+C o clic derecho para copiar", "Arrossega per seleccionar text; Ctrl+C o clic dret per copiar", "Drag to select text; Ctrl+C or right-click to copy";
    COPY_ERROR = "Copiar el error", "Copia l'error", "Copy error";
    COPY_KEY = "Copiar el nombre", "Copia el nom", "Copy name";
    DAYS = "días", "dies", "days";
    DELETE = "Borrar", "Esborra", "Delete";
    DUPLICATE = "Duplicar", "Duplica", "Duplicate";
    DELETE_BRANCH_HELP = "Se borran las claves ya leídas que están en esta rama y pasan el filtro. No se puede deshacer.", "S'esborren les claus ja llegides que són en aquesta branca i passen el filtre. No es pot desfer.", "Deletes the keys already loaded in this branch that match the filter. This cannot be undone.";
    DELETE_ITEM = "Borrar elemento", "Esborra l'element", "Delete item";
    DELETE_ITEM_TITLE = "¿Borrar este elemento?", "Vols esborrar aquest element?", "Delete this item?";
    DELETE_KEY = "¿Borrar esta clave?", "Vols esborrar aquesta clau?", "Delete this key?";
    DELETE_PROFILE = "¿Borrar la conexión?", "Vols esborrar la connexió?", "Delete this connection?";
    DELETE_PROFILE_BODY = "Se borran también su contraseña guardada y su historial. No se puede deshacer.", "També s'esborren la contrasenya desada i l'historial. No es pot desfer.", "Its saved password and history are deleted too. This cannot be undone.";
    DELETING = "Borrando…", "Esborrant…", "Deleting…";
    DROPPED = "perdidos", "perduts", "dropped";
    DROPPED_HELP = "Llegaban más deprisa de lo que se pueden enseñar.", "Arribaven més de pressa del que es poden ensenyar.", "They arrived faster than they can be shown.";
    EDIT = "Editar", "Edita", "Edit";
    EDIT_CONNECTION = "Editar conexión", "Edita la connexió", "Edit connection";
    EDIT_VALUE = "Editar el valor", "Edita el valor", "Edit value";
    EDIT_WILL_BE_LOST = "Hay un cambio sin guardar.", "Hi ha un canvi sense desar.", "There is an unsaved change.";
    EMPTY_BODY = "Elige una conexión de la lista o crea una nueva.", "Tria una connexió de la llista o crea'n una de nova.", "Pick a connection from the list or create a new one.";
    EMPTY_NAME = "(vacío)", "(buit)", "(empty)";
    EMPTY_VALUE = "Sin valor", "Sense valor", "No value";
    EVICTED = "expulsadas", "expulsades", "evicted";
    EXPIRES_IN = "Caduca en", "Caduca en", "Expires in";
    EXPIRY = "Caducidad", "Caducitat", "Expiry";
    FAVORITE_CONNECTIONS = "Favoritas", "Preferides", "Favorites";
    FIELD = "Campo", "Camp", "Field";
    FIELDS = "Campos", "Camps", "Fields";
    FILTER = "Filtrar", "Filtra", "Filter";
    FIND_FIELD = "Buscar campo", "Cerca un camp", "Find field";
    FIND_HELP = "Busca en el servidor, en todos los elementos. Admite * y ?", "Cerca al servidor, en tots els elements. Admet * i ?", "Searches every item on the server. Supports * and ?";
    FIND_MEMBER = "Buscar miembro", "Cerca un membre", "Find member";
    FOLLOW = "Seguir los nuevos", "Segueix els nous", "Follow new ones";
    FORGET_SECRET = "Olvidar", "Oblida", "Forget";
    FORMAT_JSON = "Dar formato", "Dona format", "Format";
    HIT_RATE = "Aciertos", "Encerts", "Hit rate";
    HOURS = "horas", "hores", "hours";
    IDENTIFIER = "Identificador", "Identificador", "ID";
    INDEX = "Posición", "Posició", "Index";
    IN_MEMORY = "en memoria", "en memòria", "in memory";
    IN_TOTAL = "en total", "en total", "in total";
    ITEM = "elemento", "element", "item";
    ITEMS = "elementos", "elements", "items";
    KEY = "clave", "clau", "key";
    KEYS = "claves", "claus", "keys";
    KEYS_TAB = "Claves", "Claus", "Keys";
    KEY_DENIED = "sin permiso", "sense permís", "no permission";
    KEY_FILTER = "Filtrar las leídas", "Filtra les llegides", "Filter loaded keys";
    KEY_FILTER_HELP = "Busca al momento entre las claves ya leídas, aunque falten letras por medio. Separa palabras con espacios.", "Cerca a l'instant entre les claus ja llegides, encara que hi faltin lletres pel mig. Separa les paraules amb espais.", "Searches the loaded keys instantly, even with letters missing in between. Separate words with spaces.";
    KEY_GONE = "ya no existe", "ja no existeix", "no longer exists";
    KEY_NAME = "Nombre", "Nom", "Name";
    KEY_NAME_HINT = "parte del nombre", "part del nom", "part of the name";
    KEY_NAME_HELP = "Busca en el servidor las claves con este nombre. Los caracteres especiales de Redis (* ? [ ]) se buscan tal cual.", "Cerca al servidor les claus amb aquest nom. Els caràcters especials de Redis (* ? [ ]) es cerquen tal qual.", "Searches the server for keys with this name. Redis special characters (* ? [ ]) are searched as they are.";
    KEY_TYPE = "Tipo", "Tipus", "Type";
    KEY_EXPIRY = "Caducidad", "Caducitat", "Expiry";
    KEY_EXPIRY_HELP = "La caducidad se consulta clave a clave: con muchas claves la búsqueda tarda más.", "La caducitat es consulta clau a clau: amb moltes claus la cerca triga més.", "The expiry is checked key by key: with many keys the search takes longer.";
    ANY_VALUE = "cualquiera", "qualsevol", "any";
    EXPIRY_NEVER = "sin caducidad", "sense caducitat", "no expiry";
    EXPIRY_SOME = "con caducidad", "amb caducitat", "with expiry";
    EXPIRY_WITHIN = "caduca en menos de", "caduca en menys de", "expires in less than";
    EXPIRY_BEYOND = "caduca en más de", "caduca en més de", "expires in more than";
    UNIT_SECONDS = "segundos", "segons", "seconds";
    UNIT_MINUTES = "minutos", "minuts", "minutes";
    UNIT_HOURS = "horas", "hores", "hours";
    UNIT_DAYS = "días", "dies", "days";
    WRITE_PATTERN = "Escribir patrón", "Escriu el patró", "Write pattern";
    WRITE_PATTERN_HELP = "Pasa al patrón de Redis del nombre (* cualquier texto, ? una letra), para cambiarlo a mano", "Passa al patró de Redis del nom (* qualsevol text, ? una lletra), per canviar-lo a mà", "Switches to the Redis pattern of the name (* any text, ? one character), to change it by hand";
    LEAVE_PATTERN_BODY = "Se perderá el patrón que has escrito: el filtro visual no puede representarlo.", "Es perdrà el patró que has escrit: el filtre visual no el pot representar.", "The pattern you wrote will be lost: the visual filter can't represent it.";
    NO_MATCHING_KEYS = "Ninguna clave cumple el filtro", "Cap clau compleix el filtre", "No key matches the filter";
    KEY_PATTERN = "Patrón: usuario:*", "Patró: usuari:*", "Pattern: user:*";
    KEY_PATTERN_HELP = "Busca en el servidor. * vale por cualquier texto y ? por una letra. Sin ellos se busca la clave con ese nombre exacto.", "Cerca al servidor. * val per qualsevol text i ? per una lletra. Sense ells es busca la clau amb aquest nom exacte.", "Searches on the server. * matches any text and ? a single character. Without them, it looks for a key with that exact name.";
    LANGUAGE = "Idioma", "Idioma", "Language";
    LIVE = "Actualizar cada 2 s", "Actualitza cada 2 s", "Refresh every 2 s";
    LOADING = "Cargando…", "Carregant…", "Loading…";
    LOAD_ALL = "Cargar entero", "Carrega'l sencer", "Load all";
    LOAD_THREAD_DIED = "El almacenamiento se ha detenido. Reinicia la aplicación.", "L'emmagatzematge s'ha aturat. Reinicia l'aplicació.", "Storage has stopped. Restart the app.";
    MAXIMUM = "máximo", "màxim", "max";
    MEMBER = "Miembro", "Membre", "Member";
    MEMORY = "Memoria", "Memòria", "Memory";
    MESSAGE = "Mensaje", "Missatge", "Message";
    MINUTES = "minutos", "minuts", "minutes";
    NAME = "Nombre", "Nom", "Name";
    NEVER_EXPIRES = "No caduca", "No caduca", "No expiry";
    NEW_CONNECTION = "Nueva conexión", "Connexió nova", "New connection";
    NEW_KEY = "Nueva clave", "Clau nova", "New key";
    NOT_RUN = "No se ha ejecutado", "No s'ha executat", "Not run";
    NOT_SUBSCRIBED = "Suscríbete a un canal para ver sus mensajes", "Subscriu-te a un canal per veure'n els missatges", "Subscribe to a channel to see its messages";
    NOT_YET = "La conexión con el servidor llega en una fase posterior.", "La connexió amb el servidor arriba en una fase posterior.", "Connecting to the server comes in a later phase.";
    NO_CONNECTIONS = "Todavía no hay conexiones", "Encara no hi ha connexions", "No connections yet";
    NO_EXACT_KEY = "No hay ninguna clave con ese nombre exacto. Usa * para buscar una parte: *texto*", "No hi ha cap clau amb aquest nom exacte. Fes servir * per cercar-ne una part: *text*", "No key has that exact name. Use * to search for part of it: *text*";
    NO_FILE_CHOOSER = "No se puede abrir la ventana para elegir archivos: falta zenity (sudo apt install zenity)", "No es pot obrir la finestra per triar fitxers: falta zenity (sudo apt install zenity)", "The window to choose files cannot be opened: zenity is missing (sudo apt install zenity)";
    NO_FILTER_RESULTS = "Ninguna clave leída pasa el filtro", "Cap clau llegida passa el filtre", "No loaded key matches the filter";
    NO_ITEMS = "No hay elementos", "No hi ha elements", "No items";
    NO_KEYS = "No hay claves", "No hi ha claus", "No keys";
    NO_MESSAGES = "Todavía no ha llegado ningún mensaje", "Encara no ha arribat cap missatge", "No messages yet";
    NO_MATCHES = "Nada coincide", "No hi ha cap coincidència", "Nothing matches";
    ONLY_FIRST = "Solo se ve el principio:", "Només se'n veu el principi:", "Only the beginning is shown:";
    OPEN = "Abrir", "Obre", "Open";
    OPS_PER_SECOND = "Comandos por segundo", "Ordres per segon", "Commands per second";
    OTHER_CONNECTIONS = "Otras", "Altres", "Others";
    REMOVE_FAVORITE = "Quitar de favoritas", "Treu de preferides", "Remove from favorites";
    PEAK = "pico", "pic", "peak";
    PENDING_CLOSE = "Hay trabajo sin terminar", "Hi ha feina sense acabar", "Work in progress";
    PERF = "Rendimiento", "Rendiment", "Performance";
    PERF_CONTINUOUS = "Redibujar sin parar", "Redibuixa sense parar", "Redraw continuously";
    PIN_COLUMN = "Fijar columna", "Fixa la columna", "Pin column";
    PUBLISH = "Publicar", "Publica", "Publish";
    PUBSUB = "Pub/Sub", "Pub/Sub", "Pub/Sub";
    READ_ONLY = "Solo lectura", "Només lectura", "Read-only";
    RECEIVED_BY = "Clientes que lo han recibido:", "Clients que l'han rebut:", "Clients that received it:";
    RECONNECTING = "Conexión perdida. Volviendo a conectar; los mensajes de mientras tanto se pierden.", "Connexió perduda. Tornant a connectar; els missatges de mentrestant es perden.", "Connection lost. Reconnecting; messages sent in the meantime are lost.";
    RELOAD = "Recargar", "Torna a carregar", "Reload";
    RENAME = "Renombrar", "Canvia el nom", "Rename";
    RENAME_KEY = "Cambiar el nombre", "Canvia el nom", "Rename";
    REQUIRED_FIELD = "Todos los campos necesitan un nombre", "Tots els camps necessiten un nom", "Every field needs a name";
    REQUIRED_NAME = "Ponle un nombre", "Posa-li un nom", "Give it a name";
    RETRY = "Reintentar", "Torna-ho a provar", "Retry";
    RUN = "Ejecutar", "Executa", "Run";
    RUN_DANGEROUS = "¿Ejecutar este comando?", "Vols executar aquesta ordre?", "Run this command?";
    SAVE = "Guardar", "Desa", "Save";
    SCAN_LIMIT = "En pausa: se ha llegado al máximo de la conexión", "En pausa: s'ha arribat al màxim de la connexió", "Paused: the connection's limit was reached";
    SCAN_STOPPED = "Parado", "Aturat", "Stopped";
    SCORE = "Puntuación", "Puntuació", "Score";
    SEARCH = "Buscar", "Cerca", "Search";
    SEARCHING = "Buscando…", "Cercant…", "Searching…";
    SECONDS = "segundos", "segons", "seconds";
    SECRET_SAVED = "Guardada. Escribe para cambiarla", "Desada. Escriu per canviar-la", "Saved. Type to change it";
    SECTION = "Sección", "Secció", "Section";
    SERVER = "Servidor", "Servidor", "Server";
    SESSION_DIED = "La conexión se ha cerrado por un fallo interno. Cierra la pestaña y vuelve a abrirla.", "La connexió s'ha tancat per una fallada interna. Tanca la pestanya i torna-la a obrir.", "The connection closed because of an internal error. Close the tab and open it again.";
    SETTINGS = "Ajustes", "Configuració", "Settings";
    STOP = "Parar", "Atura", "Stop";
    SUBSCRIBE = "Suscribirse", "Subscriu-m'hi", "Subscribe";
    TESTING = "Probando…", "Provant…", "Testing…";
    TEST_CONNECTION = "Probar conexión", "Prova la connexió", "Test connection";
    TEST_OK = "Conexión correcta", "Connexió correcta", "Connection OK";
    TEXT = "Texto", "Text", "Text";
    THEME_DARK = "Oscuro", "Fosc", "Dark";
    THEME_LIGHT = "Claro", "Clar", "Light";
    THEME_SYSTEM = "Según el sistema", "Segons el sistema", "System";
    TIME = "Hora", "Hora", "Time";
    TRANSACTION_OPEN = "Transacción abierta", "Transacció oberta", "Transaction open";
    TRANSACTION_WILL_BE_LOST = "Hay una transacción abierta: sus comandos no se ejecutarán.", "Hi ha una transacció oberta: les seves ordres no s'executaran.", "A transaction is open: its commands will not run.";
    TYPE = "Tipo", "Tipus", "Type";
    TYPE_TO_CONFIRM = "Escribe para confirmar:", "Escriu per confirmar:", "Type to confirm:";
    TYPE_TO_SEARCH = "Escribe para buscar", "Escriu per cercar", "Type to search";
    UNPIN_COLUMN = "Dejar de fijar", "Deixa de fixar", "Unpin";
    UNSUBSCRIBE = "Dejar de escuchar", "Deixa d'escoltar", "Unsubscribe";
    UNSUPPORTED_TYPE = "Este tipo es de un módulo de Redis. Puedes verlo con sus comandos en la consola.", "Aquest tipus és d'un mòdul de Redis. El pots veure amb les seves ordres a la consola.", "This type belongs to a Redis module. You can view it with its commands in the console.";
    UPTIME = "Encendido desde hace", "Engegat des de fa", "Uptime";
    VALUE = "Valor", "Valor", "Value";
    VIEW_LIST = "Lista", "Llista", "List";
    VIEW_TREE = "Árbol", "Arbre", "Tree";
    WITH_EXPIRY = "con caducidad", "amb caducitat", "with expiry";
    ZOOM = "Tamaño", "Mida", "Size";
}

// New versions
texts! {
    CHECK_UPDATES = "Buscar versiones nuevas al arrancar", "Cerca versions noves en arrencar", "Check for new versions on startup";
    UPDATES = "Versiones", "Versions", "Updates";
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    NOTHING_TO_OPEN_WITH = "No hay ningún programa para abrirlo", "No hi ha cap programa per obrir-ho", "There is no program to open it with";
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    OPEN_FAILED_HELP = "El sistema no tiene con qué abrirlo. Puedes copiar la dirección y abrirla tú.", "El sistema no té amb què obrir-ho. Pots copiar l'adreça i obrir-la tu.", "The system has nothing to open it with. You can copy the address and open it yourself.";
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    OPEN_FAILED_OUTSIDE = "No se ha podido abrir", "No s'ha pogut obrir", "It could not be opened";
    UPDATE_ENTER = "No se ha podido instalar. Pulsa Intro para cerrar.", "No s'ha pogut instal·lar. Prem Retorn per tancar.", "It could not be installed. Press Enter to close.";
    UPDATE_NOT_ALLOWED = "No se ha llegado a instalar. Vuelve a intentarlo, o hazlo tú en una terminal.", "No s'ha arribat a instal·lar. Torna-ho a provar, o fes-ho tu en un terminal.", "It was not installed. Try again, or do it yourself in a terminal.";
    UPDATE_PASSWORD = "Escribe tu contraseña en la ventana que se ha abierto para instalarla.", "Escriu la teva contrasenya a la finestra que s'ha obert per instal·lar-la.", "Type your password in the window that has opened to install it.";
    UPDATE_DOWNLOAD = "Descargar", "Descarrega", "Download";
    UPDATE_LATER = "Más tarde", "Més tard", "Later";
    UPDATE_NOTES = "Novedades", "Novetats", "What's new";
    UPDATE_SKIP = "Saltar esta versión", "Salta aquesta versió", "Skip this version";
    UPDATE_TITLE = "Hay una versión nueva", "Hi ha una versió nova", "A new version is available";
    UPDATE_YOU_HAVE = "Tienes la versión", "Tens la versió", "You have version";
    ABOUT = "Acerca de", "Quant a", "About";
    ABOUT_BLURB = "Cliente nativo de Redis, PostgreSQL y MongoDB.", "Client natiu de Redis, PostgreSQL i MongoDB.", "A native client for Redis, PostgreSQL and MongoDB.";
    ALL_RELEASES = "Todas las versiones", "Totes les versions", "All releases";
    CHECK_NOW = "Buscar actualizaciones", "Cerca actualitzacions", "Check for updates";
    CHECK_FAILED = "No se ha podido comprobar", "No s'ha pogut comprovar", "Could not check";
    CHECKING = "Buscando…", "Cercant…", "Checking…";
    DOWNLOADING = "Descargando…", "Descarregant…", "Downloading…";
    GENERAL = "General", "General", "General";
    LICENSE_LINE = "Código abierto con licencia MIT o Apache 2.0", "Codi obert amb llicència MIT o Apache 2.0", "Open source under the MIT or Apache 2.0 license";
    NEW_VERSION = "Versión nueva", "Versió nova", "New version";
    OPEN_GITHUB = "ThunderDB en GitHub", "ThunderDB a GitHub", "ThunderDB on GitHub";
    REPORT_ISSUE = "Informar de un problema", "Informa d'un problema", "Report a problem";
    THEME = "Tema", "Tema", "Theme";
    UP_TO_DATE = "Tienes la última versión", "Tens la darrera versió", "You have the latest version";
    UPDATE_FAILED = "No se ha podido actualizar", "No s'ha pogut actualitzar", "Could not update";
    UPDATE_INSTALLING = "Instalando: ThunderDB se cerrará y volverá a abrirse", "Instal·lant: ThunderDB es tancarà i es tornarà a obrir", "Installing: ThunderDB will close and open again";
    UPDATE_MANUAL = "Esta copia no viene del instalador: descarga la versión nueva desde la web.", "Aquesta còpia no ve de l'instal·lador: descarrega la versió nova des del web.", "This copy didn't come from the installer: download the new version from the website.";
    UPDATE_NOW = "Actualizar ahora", "Actualitza ara", "Update now";
    VERSION = "Versión", "Versió", "Version";
    VERSION_HELP = "Versión instalada: clic para buscar actualizaciones", "Versió instal·lada: clic per cercar actualitzacions", "Installed version: click to check for updates";
    WEBSITE = "Web", "Web", "Website";
}

// MongoDB
texts! {
    MG_WRITE_QUERY = "Escribir consulta", "Escriu la consulta", "Write query";
    MG_WRITE_QUERY_HELP = "Pasa al campo de filtro en JSON con la consulta de estas condiciones, para cambiarla a mano", "Passa al camp de filtre en JSON amb la consulta d'aquestes condicions, per canviar-la a mà", "Switches to the JSON filter field with these conditions' query, to change it by hand";
    MG_VISUAL_HELP = "Vuelve a las condiciones: campo, operador y valor, sin escribir JSON", "Torna a les condicions: camp, operador i valor, sense escriure JSON", "Back to the conditions: field, operator and value, without writing JSON";
    MG_LEAVE_QUERY_BODY = "Se perderá la consulta que has escrito: el filtro visual no puede representarla.", "Es perdrà la consulta que has escrit: el filtre visual no la pot representar.", "The query you wrote will be lost: the visual filter can't represent it.";
    MG_MATCHING = "documentos cumplen el filtro", "documents compleixen el filtre", "documents match the filter";
    MG_MATCHING_ONE = "documento cumple el filtro", "document compleix el filtre", "document matches the filter";
    MG_FIELD = "Campo", "Camp", "Field";
    MG_NO_FIELDS = "Aún no se conoce ningún campo", "Encara no es coneix cap camp", "No field is known yet";
    MG_DATE_HINT = "2024-05-31", "2024-05-31", "2024-05-31";
    MG_JSON_HINT = "valor en JSON", "valor en JSON", "JSON value";
    OR_WORD = "o", "o", "or";
    OP_EXISTS = "existe", "existeix", "exists";
    OP_NOT_EXISTS = "no existe", "no existeix", "does not exist";
    MG_AGGREGATE = "Agregación", "Agregació", "Aggregation";
    MG_CONSOLE = "Consola", "Consola", "Console";
    MG_CONSOLE_HELP = "Abre una consola de comandos en la base de datos seleccionada", "Obre una consola d'ordres a la base de dades seleccionada", "Opens a command console on the selected database";
    MG_CONSOLE_HINT = "Un comando en JSON, como { \"ping\": 1 } o { \"collStats\": \"pedidos\" }. Ctrl+Intro lo ejecuta.", "Una ordre en JSON, com { \"ping\": 1 } o { \"collStats\": \"comandes\" }. Ctrl+Retorn l'executa.", "A JSON command, such as { \"ping\": 1 } or { \"collStats\": \"orders\" }. Ctrl+Enter runs it.";
    MG_COUNT_HELP = "Cuenta los documentos exactos que pasan el filtro", "Compta els documents exactes que passen el filtre", "Counts exactly how many documents match the filter";
    MG_DELETE_BODY = "Solo se borra si sigue igual que cuando se leyó.", "Només s'esborra si continua igual que quan es va llegir.", "It is only deleted if it is unchanged since it was read.";
    MG_DELETE_DOC = "Borrar", "Esborra", "Delete";
    MG_DELETE_TITLE = "¿Borrar el documento?", "Esborrar el document?", "Delete this document?";
    MG_DELETED = "Documento borrado", "Document esborrat", "Document deleted";
    MG_DOC_ONE = "documento", "document", "document";
    MG_DOCS = "documentos", "documents", "documents";
    MG_EDIT_DOC = "Editar", "Edita", "Edit";
    MG_EXPORT_HELP = "Guarda en JSON todos los documentos de la búsqueda o la agregación, sin páginas", "Desa en JSON tots els documents de la cerca o l'agregació, sense pàgines", "Saves every document of the search or aggregation as JSON, without paging";
    MG_FILTER = "Filtro", "Filtre", "Filter";
    MG_FIND = "Buscar", "Cerca", "Search";
    MG_INSERTED = "Documento añadido", "Document afegit", "Document added";
    MG_NEW_DOC = "Nuevo documento", "Document nou", "New document";
    MG_NO_DOCS = "Ningún documento", "Cap document", "No documents";
    MG_NO_TABS = "Doble clic en una colección para ver sus documentos, o abre una consola", "Doble clic en una col·lecció per veure'n els documents, o obre una consola", "Double-click a collection to see its documents, or open a console";
    MG_PROJECTION = "Proyección", "Projecció", "Projection";
    MG_REPLACED = "Documento guardado", "Document desat", "Document saved";
    MG_RUN = "Ejecutar", "Executa", "Run";
    MG_SORT = "Orden", "Ordre", "Sort";
    MG_TAG_COLLECTION = "COL", "COL", "COL";
    MG_TAG_DATABASE = "BD", "BD", "DB";
    MG_TAG_INDEX = "ÍNDICE", "ÍNDEX", "INDEX";
    MG_TAG_SERIES = "SERIE", "SÈRIE", "SERIES";
    PG_FORMAT = "Formatear", "Formata", "Format";
    PG_RUN_ALL_KEYS = "Ctrl+Mayús+Intro", "Ctrl+Maj+Retorn", "Ctrl+Shift+Enter";
    PG_FORMAT_HELP = "Ordena el SQL: palabras clave en mayúsculas y una cláusula por línea. Con texto seleccionado, solo eso (Ctrl+Mayús+F)", "Endreça l'SQL: paraules clau en majúscules i una clàusula per línia. Amb text seleccionat, només això (Ctrl+Maj+F)", "Tidies the SQL: uppercase keywords and one clause per line. With a selection, only that (Ctrl+Shift+F)";
    PG_DDL_HELP = "Abre en una pestaña nueva el SQL que crea el objeto (CREATE TABLE, VIEW, FUNCTION…)", "Obre en una pestanya nova l'SQL que crea l'objecte (CREATE TABLE, VIEW, FUNCTION…)", "Opens the SQL that creates the object (CREATE TABLE, VIEW, FUNCTION…) in a new tab";
    RD_STATUS = "Estado", "Estat", "Status";
    RD_BIG_KEYS = "Claves grandes", "Claus grans", "Big keys";
    RD_SLOWLOG = "Comandos lentos", "Ordres lentes", "Slow log";
    RD_ANALYZE = "Analizar", "Analitza", "Analyze";
    RD_ANALYZE_HELP = "Recorre todas las claves con SCAN y pide a cada una su tamaño con MEMORY USAGE. En bases de datos grandes tarda: se puede parar cuando se quiera", "Recorre totes les claus amb SCAN i demana a cadascuna la seva mida amb MEMORY USAGE. En bases de dades grans triga: es pot aturar quan es vulgui", "Walks every key with SCAN and asks each one for its size with MEMORY USAGE. It takes a while on large databases: it can be stopped at any time";
    RD_BY_TYPE = "Por tipo", "Per tipus", "By type";
    RD_BY_PREFIX = "Por prefijo", "Per prefix", "By prefix";
    RD_BIGGEST = "Las que más ocupan", "Les que ocupen més", "Largest keys";
    RD_OPEN_KEY = "Abrir en Claves", "Obre a Claus", "Open in Keys";
    RD_SLOWLOG_RESET = "Vaciar", "Buida", "Clear";
    RD_SLOWLOG_RESET_HELP = "SLOWLOG RESET: borra el registro del servidor", "SLOWLOG RESET: esborra el registre del servidor", "SLOWLOG RESET: clears the server's log";
    RD_SLOWLOG_HELP = "Los comandos que han tardado más que slowlog-log-slower-than, del más reciente al más antiguo", "Les ordres que han trigat més que slowlog-log-slower-than, de la més recent a la més antiga", "Commands slower than slowlog-log-slower-than, newest first";
    RD_WHEN = "Cuándo", "Quan", "When";
    RD_DURATION = "Duración", "Durada", "Duration";
    RD_COMMAND = "Comando", "Ordre", "Command";
    RD_CLIENT = "Cliente", "Client", "Client";
    MG_SCHEMA = "Esquema", "Esquema", "Schema";
    MG_INDEXES = "Índices", "Índexs", "Indexes";
    MG_VALIDATION = "Validación", "Validació", "Validation";
    MG_SECTION_HELP = "Documentos y agregación, esquema por muestreo, índices y reglas de validación", "Documents i agregació, esquema per mostreig, índexs i regles de validació", "Documents and aggregation, sampled schema, indexes and validation rules";
    MG_SAMPLE = "Muestra de", "Mostra de", "Sample of";
    MG_DOCUMENTS = "documentos", "documents", "documents";
    MG_SAMPLE_HELP = "El esquema se deduce de una muestra aleatoria ($sample), como en Compass. Más documentos dan un resultado más fiel pero tardan más. Máximo 100.000.", "L'esquema es dedueix d'una mostra aleatòria ($sample), com a Compass. Més documents donen un resultat més fidel però triguen més. Màxim 100.000.", "The schema is inferred from a random sample ($sample), as in Compass. More documents give a truer picture but take longer. At most 100,000.";
    MG_ANALYZE = "Analizar", "Analitza", "Analyze";
    MG_SCHEMA_SAMPLED = "{n} documentos analizados", "{n} documents analitzats", "{n} documents analyzed";
    MG_SCHEMA_FIELDS = "{n} campos", "{n} camps", "{n} fields";
    MG_SCHEMA_TRUNCATED = "hay más campos de los que se muestran", "hi ha més camps dels que es mostren", "there are more fields than shown";
    MG_SCHEMA_EMPTY = "La colección está vacía", "La col·lecció és buida", "The collection is empty";
    MG_SCHEMA_ARRAY = "listas de {a} a {b} elementos", "llistes de {a} a {b} elements", "arrays of {a} to {b} items";
    MG_CREATE_INDEX = "Crear índice", "Crea un índex", "Create index";
    MG_CREATE = "Crear", "Crea", "Create";
    MG_VIEW_NO_INDEXES = "Las vistas no tienen índices propios: usan los de su colección", "Les vistes no tenen índexs propis: fan servir els de la seva col·lecció", "Views have no indexes of their own: they use their collection's";
    MG_VIEW_NO_VALIDATION = "Las vistas no tienen reglas de validación", "Les vistes no tenen regles de validació", "Views have no validation rules";
    MG_READ_ONLY_HINT = "La conexión es de solo lectura", "La connexió és de només lectura", "The connection is read-only";
    MG_INDEX_COUNT = "{n} índices", "{n} índexs", "{n} indexes";
    MG_INDEX_KEYS = "Campos", "Camps", "Keys";
    MG_INDEX_KEYS_HELP = "Campos del índice y su sentido: 1 ascendente, -1 descendente; también \"text\", \"2dsphere\" o \"hashed\". El orden de los campos importa. Ejemplo: { \"cliente\": 1, \"fecha\": -1 }.", "Camps de l'índex i el seu sentit: 1 ascendent, -1 descendent; també \"text\", \"2dsphere\" o \"hashed\". L'ordre dels camps importa. Exemple: { \"cliente\": 1, \"fecha\": -1 }.", "Index keys and direction: 1 ascending, -1 descending; also \"text\", \"2dsphere\" or \"hashed\". Key order matters. Example: { \"cliente\": 1, \"fecha\": -1 }.";
    MG_INDEX_NO_KEYS = "El índice necesita al menos un campo", "L'índex necessita almenys un camp", "The index needs at least one key";
    MG_INDEX_SIZE = "Tamaño", "Mida", "Size";
    MG_INDEX_USAGE = "Uso", "Ús", "Usage";
    MG_INDEX_USAGE_HELP = "Veces que las consultas han usado el índice desde que arrancó el servidor ($indexStats)", "Vegades que les consultes han fet servir l'índex des que va arrencar el servidor ($indexStats)", "Times queries have used the index since the server started ($indexStats)";
    MG_INDEX_OPS = "{n} usos", "{n} usos", "{n} uses";
    MG_INDEX_PROPERTIES = "Propiedades", "Propietats", "Properties";
    MG_INDEX_ID_HELP = "Índice de _id: lo crea MongoDB y no se puede borrar", "Índex de _id: el crea MongoDB i no es pot esborrar", "_id index: MongoDB creates it and it cannot be dropped";
    MG_INDEX_UNIQUE_HELP = "No deja que dos documentos tengan el mismo valor en estos campos", "No deixa que dos documents tinguin el mateix valor en aquests camps", "No two documents may have the same value in these keys";
    MG_INDEX_SPARSE_HELP = "Solo indexa los documentos que tienen el campo", "Només indexa els documents que tenen el camp", "Only indexes documents that have the field";
    MG_INDEX_HIDDEN_HELP = "Oculto al planificador: no se usa, pero se mantiene. Sirve para probar qué pasaría al borrarlo", "Ocult al planificador: no es fa servir, però es manté. Serveix per provar què passaria en esborrar-lo", "Hidden from the planner: not used but kept up to date. Useful to test dropping it";
    MG_INDEX_TTL_HELP = "Borra los documentos cuando han pasado estos segundos desde la fecha del campo (un solo campo de tipo fecha)", "Esborra els documents quan han passat aquests segons des de la data del camp (un sol camp de tipus data)", "Deletes documents this many seconds after the date in the field (a single date field)";
    MG_INDEX_PARTIAL = "Filtro parcial", "Filtre parcial", "Partial filter";
    MG_INDEX_PARTIAL_HELP = "Solo indexa los documentos que cumplen este filtro. Ocupa menos, pero las consultas tienen que incluir la condición para usarlo", "Només indexa els documents que compleixen aquest filtre. Ocupa menys, però les consultes han d'incloure la condició per fer-lo servir", "Only indexes documents matching this filter. Smaller, but queries must include the condition to use it";
    MG_INDEX_NAME_HINT = "Automático (campo_1)", "Automàtic (camp_1)", "Automatic (field_1)";
    MG_INDEXES_CHANGED = "Índices actualizados", "Índexs actualitzats", "Indexes updated";
    MG_DROP_INDEX = "Borrar índice", "Esborra l'índex", "Drop index";
    MG_DROP_INDEX_BODY = "Se borrará el índice «{name}». Las consultas que lo usan irán más lentas hasta que se vuelva a crear.", "S'esborrarà l'índex «{name}». Les consultes que el fan servir aniran més lentes fins que es torni a crear.", "The index \"{name}\" will be dropped. Queries that use it will be slower until it is created again.";
    MG_VALIDATION_ACTION = "Acción", "Acció", "Action";
    MG_VALIDATION_ACTION_HELP = "Qué pasa con un documento que no cumple las reglas: error lo rechaza; warn lo acepta y lo anota en el registro del servidor", "Què passa amb un document que no compleix les regles: error el rebutja; warn l'accepta i l'anota al registre del servidor", "What happens to a document that breaks the rules: error rejects it; warn accepts it and logs it on the server";
    MG_VALIDATION_LEVEL = "Nivel", "Nivell", "Level";
    MG_VALIDATION_LEVEL_HELP = "A qué documentos se aplica: strict a todas las escrituras; moderate solo a los que ya cumplían; off a ninguno", "A quins documents s'aplica: strict a totes les escriptures; moderate només als que ja complien; off a cap", "Which documents it applies to: strict to all writes; moderate only to those already valid; off to none";
    MG_NO_CHANGES = "No hay cambios", "No hi ha canvis", "No changes";
    MG_DISCARD = "Descartar cambios", "Descarta els canvis", "Discard changes";
    MG_FROM_SCHEMA = "Generar desde el esquema", "Genera des de l'esquema", "Generate from schema";
    MG_FROM_SCHEMA_HELP = "Escribe un $jsonSchema con los tipos vistos en la muestra; obligatorios los campos que salen en todos los documentos. Revísalo antes de guardar.", "Escriu un $jsonSchema amb els tipus vistos a la mostra; obligatoris els camps que surten a tots els documents. Revisa'l abans de desar.", "Writes a $jsonSchema with the types seen in the sample; fields present in every document become required. Review it before saving.";
    MG_FROM_SCHEMA_NEEDS = "Analiza antes el esquema en la pestaña Esquema", "Analitza abans l'esquema a la pestanya Esquema", "Analyze the schema in the Schema tab first";
    MG_NO_VALIDATION = "Esta colección no tiene reglas. Escribe un filtro o un $jsonSchema y guarda.", "Aquesta col·lecció no té regles. Escriu un filtre o un $jsonSchema i desa.", "This collection has no rules. Write a filter or a $jsonSchema and save.";
    MG_VALIDATION_EDIT = "Reglas: un filtro o un $jsonSchema que tienen que cumplir los documentos", "Regles: un filtre o un $jsonSchema que han de complir els documents", "Rules: a filter or a $jsonSchema documents must match";
    MG_VALIDATION_SAVED = "Reglas de validación guardadas", "Regles de validació desades", "Validation rules saved";
    MG_ADD_STAGE = "Añadir etapa", "Afegeix una etapa", "Add stage";
    MG_ADD_STAGE_HELP = "Añade al final del pipeline la plantilla de una etapa", "Afegeix al final del pipeline la plantilla d'una etapa", "Appends a stage template to the end of the pipeline";
    MG_TAG_FIELD = "campo", "camp", "field";
    MG_TAG_OPERATOR = "operador", "operador", "operator";
    MG_TAG_STAGE = "etapa", "etapa", "stage";
    MG_TAG_VALUE = "valor", "valor", "value";
    MG_NOT_A_NUMBER = "Tiene que ser un número entero", "Ha de ser un nombre enter", "It must be a whole number";
    MG_OPTIONS = "Opciones", "Opcions", "Options";
    MG_OPTIONS_HELP = "Proyección, orden, collation, índice, tiempo máximo, skip y limit", "Projecció, ordre, collation, índex, temps màxim, skip i limit", "Projection, sort, collation, index, time limit, skip and limit";
    MG_RESET = "Restablecer", "Restableix", "Reset";
    MG_RESET_HELP = "Vacía el filtro y las opciones y vuelve a buscar", "Buida el filtre i les opcions i torna a cercar", "Clears the filter and the options and searches again";
    MG_HELP_FILTER = "Qué documentos se buscan, en JSON (Extended JSON relajado). Ejemplos: { \"estado\": \"enviado\" } · { \"edad\": { \"$gte\": 30 } } · { \"_id\": { \"$oid\": \"…\" } }. Al escribir se sugieren los campos y los operadores; Ctrl+Espacio las abre siempre, Intro ejecuta.", "Quins documents es cerquen, en JSON (Extended JSON relaxat). Exemples: { \"estado\": \"enviado\" } · { \"edad\": { \"$gte\": 30 } } · { \"_id\": { \"$oid\": \"…\" } }. En escriure se suggereixen els camps i els operadors; Ctrl+Espai les obre sempre, Intro executa.", "Which documents to find, in JSON (relaxed Extended JSON). Examples: { \"estado\": \"enviado\" } · { \"edad\": { \"$gte\": 30 } } · { \"_id\": { \"$oid\": \"…\" } }. Fields and operators are suggested as you type; Ctrl+Space always opens them, Enter runs.";
    MG_HELP_PROJECT = "Qué campos se devuelven. 1 para incluir y 0 para quitar (no se pueden mezclar, salvo _id). Ejemplo: { \"nombre\": 1, \"email\": 1, \"_id\": 0 }.", "Quins camps es retornen. 1 per incloure i 0 per treure (no es poden barrejar, llevat de _id). Exemple: { \"nombre\": 1, \"email\": 1, \"_id\": 0 }.", "Which fields are returned. 1 to include and 0 to exclude (they cannot be mixed, except _id). Example: { \"nombre\": 1, \"email\": 1, \"_id\": 0 }.";
    MG_HELP_SORT = "Orden de los documentos: 1 ascendente, -1 descendente. Con varios campos manda el primero. Ejemplo: { \"fecha\": -1, \"_id\": 1 }.", "Ordre dels documents: 1 ascendent, -1 descendent. Amb diversos camps mana el primer. Exemple: { \"fecha\": -1, \"_id\": 1 }.", "Document order: 1 ascending, -1 descending. With several fields the first one wins. Example: { \"fecha\": -1, \"_id\": 1 }.";
    MG_HELP_COLLATION = "Reglas de idioma para comparar y ordenar textos. locale es obligatorio; strength 1 no distingue acentos ni mayúsculas, 2 distingue acentos pero no mayúsculas. Ejemplo: { \"locale\": \"es\", \"strength\": 2 }.", "Regles d'idioma per comparar i ordenar textos. locale és obligatori; strength 1 no distingeix accents ni majúscules, 2 distingeix accents però no majúscules. Exemple: { \"locale\": \"ca\", \"strength\": 2 }.", "Language rules to compare and sort strings. locale is required; strength 1 ignores accents and case, 2 compares accents but not case. Example: { \"locale\": \"en\", \"strength\": 2 }.";
    MG_HELP_HINT = "Obliga a usar un índice: su nombre (email_1) o sus campos ({ \"email\": 1 }). Sirve para comparar planes; si el índice no existe, la búsqueda falla.", "Obliga a fer servir un índex: el seu nom (email_1) o els seus camps ({ \"email\": 1 }). Serveix per comparar plans; si l'índex no existeix, la cerca falla.", "Forces an index: its name (email_1) or its fields ({ \"email\": 1 }). Useful to compare plans; the search fails if the index does not exist.";
    MG_HELP_MAX_TIME = "Tiempo máximo en el servidor, en milisegundos. Si se pasa, el servidor para la búsqueda. Vacío: el del perfil.", "Temps màxim al servidor, en mil·lisegons. Si es passa, el servidor atura la cerca. Buit: el del perfil.", "Maximum time on the server, in milliseconds. If exceeded, the server stops the search. Empty: the profile's.";
    MG_HELP_SKIP = "Documentos que se saltan al principio. Las páginas empiezan a contar desde aquí.", "Documents que se salten al principi. Les pàgines comencen a comptar des d'aquí.", "Documents skipped at the start. Pages count from here.";
    MG_HELP_LIMIT = "Máximo de documentos en total, repartidos en páginas. Vacío o 0: sin límite. También vale para Contar y Exportar.", "Màxim de documents en total, repartits en pàgines. Buit o 0: sense límit. També val per Comptar i Exportar.", "Maximum documents in total, split into pages. Empty or 0: no limit. Also applies to Count and Export.";
    PIN_CURRENT = "Anclar la consulta actual", "Ancora la consulta actual", "Pin the current query";
    UNPIN_CURRENT = "Desanclar la consulta actual", "Desancora la consulta actual", "Unpin the current query";
    FAVORITES = "Ancladas", "Ancorades", "Pinned";
    NO_FAVORITES = "Ancla una consulta con la estrella para tenerla siempre aquí", "Ancora una consulta amb l'estrella per tenir-la sempre aquí", "Pin a query with the star to keep it here";
    PIN = "Anclar", "Ancora", "Pin";
    UNPIN = "Desanclar", "Desancora", "Unpin";
    RECENT = "Recientes", "Recents", "Recent";
    MG_VIEW_TABLE = "Tabla", "Taula", "Table";
    MG_VIEW_JSON = "JSON", "JSON", "JSON";
    MG_VIEW_TREE = "Árbol", "Arbre", "Tree";
    MG_VIEW_HELP = "Cómo se ven los documentos. Se recuerda en cada conexión.", "Com es veuen els documents. Es recorda a cada connexió.", "How documents are shown. Remembered for each connection.";
    MG_MORE_LINES = "líneas más: doble clic para ver el documento entero", "línies més: doble clic per veure el document sencer", "more lines: double-click to see the whole document";
    MG_CLONE_DOC = "Clonar", "Clona", "Clone";
    MG_COPIED = "Documento copiado", "Document copiat", "Document copied";
    MG_VIEW_READONLY = "Es una vista: solo lectura", "És una vista: només lectura", "It is a view: read-only";
}

// PostgreSQL
texts! {
    ACTUAL = "reales", "reals", "actual";
    ADD_ROW = "Añadir fila", "Afegeix una fila", "Add row";
    APPLIED = "Cambios aplicados:", "Canvis aplicats:", "Changes applied:";
    APPLY = "Aplicar", "Aplica", "Apply";
    APPLY_BODY = "Se ejecutará en una transacción. Si alguna fila ha cambiado desde que se leyó, no se aplicará nada.", "S'executarà en una transacció. Si alguna fila ha canviat des que es va llegir, no s'aplicarà res.", "It runs in a transaction. If any row has changed since it was read, nothing is applied.";
    APPLY_FILTER = "Filtrar", "Filtra", "Filter";
    APPLY_TITLE = "¿Aplicar los cambios?", "Aplicar els canvis?", "Apply the changes?";
    COUNT_ROWS = "Contar", "Compta", "Count";
    COUNT_ROWS_HELP = "Cuenta las filas exactas con el filtro (puede tardar en tablas grandes)", "Compta les files exactes amb el filtre (pot trigar en taules grans)", "Counts the exact rows matching the filter (can be slow on large tables)";
    DATA_CLOSE = "Hay cambios sin aplicar: al cerrar se perderán.", "Hi ha canvis sense aplicar: en tancar es perdran.", "There are unapplied changes: they will be lost on close.";
    DEFAULT_VALUE = "Por defecto", "Per defecte", "Default";
    DELETE_ROW = "Borrar fila", "Esborra la fila", "Delete row";
    DELETE_ROW_HELP = "Marca la fila seleccionada para borrarla (o la desmarca)", "Marca la fila seleccionada per esborrar-la (o la desmarca)", "Marks the selected row for deletion (or unmarks it)";
    DISCARD = "Descartar", "Descarta", "Discard";
    FILTER_HINT = "id > 100 AND nombre ILIKE 'a%'", "id > 100 AND nom ILIKE 'a%'", "id > 100 AND name ILIKE 'a%'";
    INSERT_NAME = "Escribir", "Escriu", "Insert";
    INSERT_NAME_HELP = "Escribe el nombre en el editor", "Escriu el nom a l'editor", "Inserts the name into the editor";
    NEXT_PAGE = "Página siguiente", "Pàgina següent", "Next page";
    NO_PRIMARY_KEY = "Sin clave primaria: solo lectura", "Sense clau primària: només lectura", "No primary key: read-only";
    NOT_A_TABLE = "Es una vista: solo lectura", "És una vista: només lectura", "It is a view: read-only";
    PAGE = "página", "pàgina", "page";
    PENDING_CHANGES = "cambios pendientes", "canvis pendents", "pending changes";
    PREVIOUS_PAGE = "Página anterior", "Pàgina anterior", "Previous page";
    VIEW_DATA = "Datos", "Dades", "Data";
    OPEN_DATA = "Ver datos", "Veure les dades", "View data";
    OPEN_DATA_HINT = "Haz doble clic en una tabla para ver sus datos", "Fes doble clic en una taula per veure'n les dades", "Double-click a table to view its data";
    VIEW_DDL = "Ver DDL", "Veure el DDL", "View DDL";
    INSERT_IN_QUERY = "Insertar el nombre en la consulta", "Insereix el nom a la consulta", "Insert the name into the query";
    ADD_CONDITION = "Añadir condición", "Afegeix una condició", "Add condition";
    REMOVE_CONDITION = "Quitar la condición", "Treu la condició", "Remove the condition";
    MATCH = "Cumplir:", "Complir:", "Match:";
    MATCH_ALL = "todas (AND)", "totes (AND)", "all (AND)";
    MATCH_ANY = "alguna (OR)", "alguna (OR)", "any (OR)";
    CLEAR_FILTER = "Quitar filtro", "Treu el filtre", "Clear filter";
    WRITE_SQL = "Escribir SQL", "Escriu SQL", "Write SQL";
    WRITE_SQL_HELP = "Pasa a un campo WHERE con el SQL del filtro, para cambiarlo a mano", "Passa a un camp WHERE amb l'SQL del filtre, per canviar-lo a mà", "Switches to a WHERE field with the filter's SQL, to change it by hand";
    VISUAL_FILTER = "Filtro visual", "Filtre visual", "Visual filter";
    LEAVE_SQL_TITLE = "¿Volver al filtro visual?", "Tornar al filtre visual?", "Back to the visual filter?";
    LEAVE_SQL_BODY = "Se perderá el SQL que has escrito: el filtro visual no puede representarlo.", "Es perdrà l'SQL que has escrit: el filtre visual no el pot representar.", "The SQL you wrote will be lost: the visual filter can't represent it.";
    LEAVE_SQL = "Volver", "Torna", "Go back";
    INCOMPLETE = "incompleta: no se aplica", "incompleta: no s'aplica", "incomplete: not applied";
    VALUE_HINT = "valor", "valor", "value";
    LIST_HINT = "a, b, c", "a, b, c", "a, b, c";
    AND_WORD = "y", "i", "and";
    MATCHING = "filas cumplen el filtro", "files compleixen el filtre", "rows match the filter";
    MATCHING_ONE = "fila cumple el filtro", "fila compleix el filtre", "row matches the filter";
    COUNTING = "Contando…", "Comptant…", "Counting…";
    SEARCH_TEXT_HINT = "Buscar en las columnas de texto", "Cerca a les columnes de text", "Search the text columns";
    SEARCH_TEXT_HELP = "Filas con el texto en alguna columna de texto, sin distinguir mayúsculas ni tildes. Se suma al filtro.", "Files amb el text en alguna columna de text, sense distingir majúscules ni accents. S'afegeix al filtre.", "Rows with the text in any text column, ignoring case and accents. It adds to the filter.";
    NO_TEXT_COLUMNS = "La tabla no tiene columnas de texto", "La taula no té columnes de text", "The table has no text columns";
    CLEAR_SEARCH = "Borrar la búsqueda", "Esborra la cerca", "Clear the search";
    FILTER_BY_VALUE = "Filtrar por este valor", "Filtra per aquest valor", "Filter by this value";
    EXCLUDE_VALUE = "Excluir este valor", "Exclou aquest valor", "Exclude this value";
    MENU_IS_NULL = "Es nulo", "És nul", "Is null";
    MENU_NOT_NULL = "No es nulo", "No és nul", "Is not null";
    COPY_VALUE = "Copiar valor", "Copia el valor", "Copy value";
    SORT_ASC = "Ordenar ascendente", "Ordena ascendent", "Sort ascending";
    SORT_DESC = "Ordenar descendente", "Ordena descendent", "Sort descending";
    SORT_NONE = "Quitar orden", "Treu l'ordre", "Remove sort";
    HIDE_COLUMN = "Ocultar columna", "Amaga la columna", "Hide column";
    SHOW_ALL_COLUMNS = "Mostrar todas las columnas", "Mostra totes les columnes", "Show all columns";
    HIDDEN_COLUMNS = "columnas ocultas", "columnes amagades", "hidden columns";
    HIDDEN_COLUMN = "columna oculta", "columna amagada", "hidden column";
    OP_EQUALS = "es igual a", "és igual a", "is equal to";
    OP_NOT_EQUALS = "no es igual a", "no és igual a", "is not equal to";
    OP_CONTAINS = "contiene", "conté", "contains";
    OP_NOT_CONTAINS = "no contiene", "no conté", "does not contain";
    OP_STARTS = "empieza por", "comença per", "starts with";
    OP_ENDS = "termina en", "acaba en", "ends with";
    OP_BETWEEN = "entre", "entre", "between";
    OP_TRUE = "es verdadero", "és cert", "is true";
    OP_FALSE = "es falso", "és fals", "is false";
    OP_NULL = "es nulo", "és nul", "is null";
    OP_NOT_NULL = "no es nulo", "no és nul", "is not null";
    OP_IN_LIST = "está en la lista", "és a la llista", "is in the list";
    VIEW_DATA_HELP = "Abre los datos de la tabla (también con doble clic)", "Obre les dades de la taula (també amb doble clic)", "Opens the table's data (also with a double-click)";
    AUTOCOMMIT_HELP = "Activado, cada sentencia se confirma sola. Desactivado, se abre una transacción que hay que confirmar o deshacer.", "Activat, cada sentència es confirma sola. Desactivat, s'obre una transacció que cal confirmar o desfer.", "On, each statement commits by itself. Off, a transaction opens that you must commit or roll back.";
    COMMIT = "Confirmar", "Confirma", "Commit";
    COST = "coste", "cost", "cost";
    DANGER_ALTER = "Cambia la estructura", "Canvia l'estructura", "Changes the structure";
    DANGER_BODY = "Estas sentencias pueden borrar o cambiar muchos datos de golpe.", "Aquestes sentències poden esborrar o canviar moltes dades de cop.", "These statements can delete or change a lot of data at once.";
    DANGER_DELETE = "DELETE sin WHERE: borra todas las filas", "DELETE sense WHERE: esborra totes les files", "DELETE without WHERE: deletes every row";
    DANGER_DROP = "Borra un objeto", "Esborra un objecte", "Drops an object";
    DANGER_TITLE = "¿Ejecutar sentencias peligrosas?", "Executar sentències perilloses?", "Run dangerous statements?";
    DANGER_TRUNCATE = "Vacía la tabla", "Buida la taula", "Empties the table";
    DANGER_UPDATE = "UPDATE sin WHERE: cambia todas las filas", "UPDATE sense WHERE: canvia totes les files", "UPDATE without WHERE: changes every row";
    ESTIMATED = "estimadas", "estimades", "estimated";
    EXECUTION = "Ejecución", "Execució", "Execution";
    EXPLAIN = "Explicar", "Explica", "Explain";
    EXPLAIN_ANALYZE = "Ejecutar y medir (ANALYZE)", "Executa i mesura (ANALYZE)", "Run and measure (ANALYZE)";
    EXPLAIN_ANALYZE_HELP = "Ejecuta la sentencia de verdad para medir cada paso", "Executa la sentència de veritat per mesurar cada pas", "Actually runs the statement to measure each step";
    EXPLAIN_PLAN = "Plan estimado", "Pla estimat", "Estimated plan";
    EXPLAIN_WRITES = "ANALYZE ejecuta la sentencia de verdad. Se hará dentro de una transacción que se deshace al terminar, pero lo que no es transaccional (secuencias, llamadas externas) no se deshace.", "ANALYZE executa la sentència de veritat. Es farà dins d'una transacció que es desfà en acabar, però el que no és transaccional (seqüències, crides externes) no es desfà.", "ANALYZE actually runs the statement. It runs inside a transaction that is rolled back afterwards, but anything non-transactional (sequences, external calls) is not undone.";
    EXPORT = "Exportar", "Exporta", "Export";
    EXPORT_HELP = "Vuelve a ejecutar la consulta y guarda todas sus filas, sin límite", "Torna a executar la consulta i desa totes les files, sense límit", "Runs the query again and saves all its rows, without a limit";
    EXPORT_ONLY_READS = "Solo se pueden exportar consultas de lectura (SELECT, VALUES, WITH)", "Només es poden exportar consultes de lectura (SELECT, VALUES, WITH)", "Only read queries can be exported (SELECT, VALUES, WITH)";
    EXPORTED = "Exportadas", "Exportades", "Exported";
    EXPORTING = "Exportando…", "Exportant…", "Exporting…";
    LOAD_MORE = "Seguir cargando", "Continua carregant", "Load more";
    LOAD_MORE_HELP = "Pide las filas siguientes a la misma consulta, sin volver a ejecutarla", "Demana les files següents a la mateixa consulta, sense tornar-la a executar", "Fetches the next rows of the same query without running it again";
    MORE_ROWS = "Hay más filas", "Hi ha més files", "There are more rows";
    PLAN = "Plan", "Pla", "Plan";
    PLANNING = "Planificación", "Planificació", "Planning";
    RESULT_FILE = "resultado", "resultat", "result";
    ROLLBACK = "Deshacer", "Desfés", "Roll back";
    RUN_ANYWAY = "Ejecutar", "Executa", "Run";
    TX_CLOSE = "Hay una transacción sin confirmar: al cerrar se deshará.", "Hi ha una transacció sense confirmar: en tancar es desfarà.", "There is an uncommitted transaction: it will be rolled back on close.";
    TX_FAILED = "Transacción con error", "Transacció amb error", "Transaction failed";
    TX_OPEN = "Transacción abierta", "Transacció oberta", "Transaction open";
    AFFECTED = "filas", "files", "rows";
    AFFECTED_ONE = "fila", "fila", "row";
    APPROX_ROWS = "filas", "files", "rows";
    COLUMNS_GROUP = "Columnas", "Columnes", "Columns";
    CONSTRAINTS_GROUP = "Restricciones", "Restriccions", "Constraints";
    DATABASE = "Base de datos", "Base de dades", "Database";
    EXPLORER = "Explorador", "Explorador", "Explorer";
    FUNCTIONS_GROUP = "Funciones", "Funcions", "Functions";
    HINT = "Sugerencia", "Suggeriment", "Hint";
    HISTORY = "Historial", "Historial", "History";
    INDEXES_GROUP = "Índices", "Índexs", "Indexes";
    KEYS_GROUP = "Claves", "Claus", "Keys";
    MATVIEWS_GROUP = "Vistas materializadas", "Vistes materialitzades", "Materialized views";
    NEW_QUERY = "Nueva consulta", "Nova consulta", "New query";
    NO_HISTORY = "Todavía no se ha ejecutado nada", "Encara no s'ha executat res", "Nothing has been run yet";
    NO_QUERY_TABS = "No hay ninguna consulta abierta", "No hi ha cap consulta oberta", "No query is open";
    QUERY = "Consulta", "Consulta", "Query";
    RECONNECTED = "Se había perdido la conexión y se ha abierto otra: las tablas temporales, los SET y la transacción que hubiera se han perdido.", "S'havia perdut la connexió i se n'ha obert una altra: les taules temporals, els SET i la transacció que hi hagués s'han perdut.", "The connection was lost and a new one was opened: temporary tables, SET values and any open transaction were lost.";
    REFRESH = "Refrescar", "Refresca", "Refresh";
    REFRESH_HELP = "Vuelve a leer lo seleccionado, o todo si no hay nada seleccionado", "Torna a llegir el que hi ha seleccionat, o tot si no hi ha res seleccionat", "Reloads the selection, or everything if nothing is selected";
    RUN_ALL = "Ejecutar todo", "Executa-ho tot", "Run all";
    RUN_HINT = "Ctrl+Intro ejecuta la sentencia del cursor o lo seleccionado. Ctrl+Mayús+Intro, todo el texto. Ctrl+Espacio sugiere nombres.", "Ctrl+Retorn executa la sentència del cursor o la selecció. Ctrl+Maj+Retorn, tot el text. Ctrl+Espai suggereix noms.", "Ctrl+Enter runs the statement at the cursor or the selection. Ctrl+Shift+Enter runs everything. Ctrl+Space suggests names.";
    RUN_STATEMENT = "Ejecutar", "Executa", "Run";
    SEQUENCES_GROUP = "Secuencias", "Seqüències", "Sequences";
    SHOWING_FIRST = "Se muestran las primeras", "Es mostren les primeres", "Showing the first";
    SHOWING_OF = "de", "de", "of";
    SHOWING_LIMIT = "El límite se cambia en el perfil.", "El límit es canvia al perfil.", "The limit is set in the connection profile.";
    STATEMENTS_NOT_RUN = "Las sentencias siguientes no se han ejecutado.", "Les sentències següents no s'han executat.", "The following statements were not run.";
    SYSTEM = "sistema", "sistema", "system";
    TABLES_GROUP = "Tablas", "Taules", "Tables";
    TAG_AGGREGATE = "AGR", "AGR", "AGG";
    TAG_COLUMN = "COL", "COL", "COL";
    TAG_CONSTRAINT = "CHECK", "CHECK", "CHECK";
    TAG_DATABASE = "BD", "BD", "DB";
    TAG_FUNCTION = "FN", "FN", "FN";
    TAG_INDEX = "ÍNDICE", "ÍNDEX", "INDEX";
    TAG_KEY = "CLAVE", "CLAU", "KEY";
    TAG_MATVIEW = "VM", "VM", "MV";
    TAG_PROCEDURE = "PROC", "PROC", "PROC";
    TAG_SCHEMA = "ESQ", "ESQ", "SCH";
    TAG_SEQUENCE = "SEC", "SEQ", "SEQ";
    TAG_TABLE = "TABLA", "TAULA", "TABLE";
    TAG_TRIGGER = "TRIG", "TRIG", "TRIG";
    TAG_TYPE = "TIPO", "TIPUS", "TYPE";
    TAG_VIEW = "VISTA", "VISTA", "VIEW";
    TRIGGERS_GROUP = "Triggers", "Disparadors", "Triggers";
    TYPES_GROUP = "Tipos", "Tipus", "Types";
    VIEWS_GROUP = "Vistas", "Vistes", "Views";
}

#[cfg(test)]
mod tests {
    use super::{number, set_lang};
    use thunderdb_core::Lang;

    #[test]
    fn thousands() {
        set_lang(Lang::Es);
        assert_eq!(number(0), "0");
        assert_eq!(number(999), "999");
        assert_eq!(number(1_000), "1.000");
        assert_eq!(number(1_234_567), "1.234.567");
    }
}
