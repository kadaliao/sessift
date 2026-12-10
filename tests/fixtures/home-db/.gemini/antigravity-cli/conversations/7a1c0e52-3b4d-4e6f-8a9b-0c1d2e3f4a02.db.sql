-- The parts of a conversation database (conversations/<id>.db) that sessift reads.
CREATE TABLE `trajectory_meta` (`trajectory_id` text,`cascade_id` text,`trajectory_type` integer,`source` integer,PRIMARY KEY (`trajectory_id`));
CREATE TABLE `steps` (`idx` integer,`step_type` integer NOT NULL DEFAULT 0,`status` integer NOT NULL DEFAULT 0,`has_subtrajectory` numeric NOT NULL DEFAULT false,`metadata` blob,`error_details` blob,`permissions` blob,`task_details` blob,`render_info` blob,`step_payload` blob,`step_format` integer NOT NULL DEFAULT 0,PRIMARY KEY (`idx`));
CREATE TABLE `trajectory_metadata_blob` (`id` text DEFAULT "main",`data` blob,PRIMARY KEY (`id`));
-- As the main conversation's, plus 5 parent conversation and 17 nesting depth.
INSERT INTO trajectory_metadata_blob VALUES ('main', X'0A270A2566696C653A2F2F2F55736572732F616C6963652F776F726B2F626C6F67253230706F737473120C08F48090CD061080CAB5EE012A2437613163306535322D336234642D346536662D386139622D306331643265336634613031322437613163306535322D336234642D346536662D386139622D3063316432653366346130313A2566696C653A2F2F2F55736572732F616C6963652F776F726B2F626C6F67253230706F73747388010192011364656661756C742D636C692D70726F6A656374');
